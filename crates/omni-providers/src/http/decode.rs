//! Response `Content-Encoding` decoding, incremental and bounded.
//!
//! The body reader (`body.rs`) pushes wire bytes in as its framing yields them
//! and pulls decoded bytes out. Nothing waits for the end of the body: each
//! pull returns whatever the codings can already produce, so an SSE stream
//! the upstream flushes per event reaches the parser per event.
//!
//! **Bounded.** A pull produces at most [`OUT_CHUNK`] bytes, and a coding is
//! only ever asked for more when the reader asks; a small compressed input
//! that expands enormously is never materialised. A layer takes more input
//! only when it made no progress on what it holds, and what it may hold
//! unconsumed is capped ([`MAX_STALLED`]), so no layer buffers more than that
//! plus one piece from below — whatever the layer's state, even after its
//! stream ended. Buffered readers cap the decoded total
//! (`ResponseBody::text`). Window memory: brotli's large-window extension is
//! refused (16 MiB, RFC 7932); zstd keeps its default ceiling
//! (`ZSTD_WINDOWLOG_LIMIT_DEFAULT`, 128 MiB), what reqwest's decoder accepts.
//!
//! **Codings.** `gzip` (and `x-gzip`; concatenated members, zero padding
//! between them skipped, CRC and size checked), `deflate` (zlib-wrapped, or
//! raw deflate when the first two bytes are not a zlib header — the
//! browser/undici fallback), `br`, `zstd` (concatenated frames), and
//! `identity`. A stacked list (`gzip, br`) names the order the server applied
//! them, so they are undone last first. An unknown coding anywhere in the list
//! turns decoding off, as undici does: the body passes through raw and the
//! headers stay as received, so a mislabelled body (`utf-8`) still reads and
//! an error status keeps its classification.
//!
//! **Ends.** A body whose framing ended with a coding mid-stream is truncated
//! (at the end of the body). A `deflate` or `br` stream accepts nothing after
//! its end: the first byte past it fails the read at once as trailing data,
//! never waiting for the end of the body. An empty body decodes to empty.

use bytes::{Buf, Bytes, BytesMut};
use flate2::{Decompress, FlushDecompress, Status};

use super::HttpError;

/// The most decoded bytes one pull produces.
pub(crate) const OUT_CHUNK: usize = 32 * 1024;
/// undici's ceiling on a `Content-Encoding` chain.
const MAX_CODINGS: usize = 5;
/// A gzip header (with its optional name, comment and extra field) longer
/// than this is refused rather than buffered.
const MAX_GZIP_HEADER: usize = 64 * 1024;
/// The most input a layer holds while making no progress on it. Only a gzip
/// header legitimately needs this much; every other coding consumes what it
/// is given, or needs a few bytes (a zlib header, a gzip trailer).
const MAX_STALLED: usize = MAX_GZIP_HEADER;

fn failed(reason: impl Into<String>) -> HttpError {
    HttpError::ContentDecoding(reason.into())
}

/// The decoder a response's `Content-Encoding` asks for: `Ok(None)` when it
/// names nothing (absent, empty, or `identity` only), or names a coding this
/// decoder does not know — then the body is read as received (undici clears
/// its decoders the same way).
pub(crate) fn for_header(value: Option<&str>) -> Result<Option<ContentDecoder>, HttpError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let mut codings = Vec::new();
    for token in value.split(',') {
        let token = token.trim_matches(|c| c == ' ' || c == '\t');
        let coding = if token.is_empty() || token.eq_ignore_ascii_case("identity") {
            continue;
        } else if token.eq_ignore_ascii_case("gzip") || token.eq_ignore_ascii_case("x-gzip") {
            Coding::Gzip(Gzip::new())
        } else if token.eq_ignore_ascii_case("deflate") {
            Coding::Deflate(Deflate::Undecided)
        } else if token.eq_ignore_ascii_case("br") {
            Coding::Brotli(Brotli::new())
        } else if token.eq_ignore_ascii_case("zstd") {
            Coding::Zstd(Zstd::new()?)
        } else {
            return Ok(None);
        };
        codings.push(coding);
    }
    if codings.len() > MAX_CODINGS {
        return Err(failed(format!("more than {MAX_CODINGS} content-encodings")));
    }
    if codings.is_empty() {
        return Ok(None);
    }
    // Applied first is listed first, so it is undone last.
    codings.reverse();
    Ok(Some(ContentDecoder {
        layers: codings
            .into_iter()
            .map(|coding| Layer {
                coding,
                input: BytesMut::new(),
                fed: false,
            })
            .collect(),
        ended: false,
        finished: false,
        wire_read: 0,
        wire_cap: None,
    }))
}

/// A chain of codings between the wire and the body reader.
pub(crate) struct ContentDecoder {
    /// `layers[0]` reads wire bytes; the last one yields the body.
    layers: Vec<Layer>,
    /// The framing delivered its last wire byte.
    ended: bool,
    /// Every layer reached a clean end after `ended`.
    finished: bool,
    /// Wire bytes pushed so far, and the most a buffered read accepts.
    wire_read: usize,
    wire_cap: Option<usize>,
}

struct Layer {
    coding: Coding,
    /// Bytes this layer has not consumed yet.
    input: BytesMut,
    /// Whether any input ever reached this layer (an empty body is no error).
    fed: bool,
}

impl ContentDecoder {
    /// Caps the wire bytes a buffered read takes in, as `ResponseBody::text`
    /// caps the decoded ones: an encoded body that decodes to little or
    /// nothing is otherwise read without end.
    pub(crate) fn cap_wire(&mut self, limit: usize) {
        self.wire_cap = Some(limit);
    }

    /// Wire bytes as the framing yields them; `None` when the framing ended,
    /// after which pulls drain and check the codings' ends.
    pub(crate) fn push(&mut self, wire: Option<&[u8]>) -> Result<(), HttpError> {
        let Some(wire) = wire else {
            self.ended = true;
            return Ok(());
        };
        self.wire_read = self.wire_read.saturating_add(wire.len());
        if let Some(limit) = self.wire_cap
            && self.wire_read > limit
        {
            return Err(HttpError::InvalidResponse(format!(
                "error body exceeds {limit} bytes"
            )));
        }
        if let Some(first) = self.layers.first_mut()
            && !wire.is_empty()
        {
            first.input.extend_from_slice(wire);
            first.fed = true;
        }
        Ok(())
    }

    /// Whether everything decoded has been pulled and every coding ended well.
    pub(crate) fn finished(&self) -> bool {
        self.finished
    }

    /// The next decoded bytes (at most [`OUT_CHUNK`]); `None` when the codings
    /// need more wire bytes, or — after the framing ended — when the body is
    /// complete.
    pub(crate) fn pull(&mut self) -> Result<Option<Bytes>, HttpError> {
        if self.finished {
            return Ok(None);
        }
        let last = self.layers.len().saturating_sub(1);
        let out = self.pull_layer(last)?;
        if out.is_none() && self.ended {
            self.finished = true;
        }
        Ok(out)
    }

    fn pull_layer(&mut self, i: usize) -> Result<Option<Bytes>, HttpError> {
        let mut out = vec![0; OUT_CHUNK];
        loop {
            let Some(layer) = self.layers.get_mut(i) else {
                return Ok(None);
            };
            let (used, made) = layer.coding.step(&layer.input, &mut out)?;
            layer.input.advance(used);
            if made > 0 {
                out.truncate(made);
                return Ok(Some(out.into()));
            }
            if used > 0 {
                continue;
            }
            // No progress. A stream that ended takes no more input, and a
            // stalled layer is never handed more than `MAX_STALLED` plus one
            // piece: input only grows past this point.
            let name = layer.coding.name();
            if !layer.input.is_empty() && layer.coding.ended() {
                return Err(failed(format!(
                    "{name}: trailing data after the end of the stream"
                )));
            }
            if layer.input.len() > MAX_STALLED {
                return Err(failed(format!("{name}: input not consumed")));
            }
            // This layer needs input from the one before it.
            let more = match i.checked_sub(1) {
                Some(before) => self.pull_layer(before)?,
                None => None,
            };
            let Some(layer) = self.layers.get_mut(i) else {
                return Ok(None);
            };
            if let Some(bytes) = more {
                layer.input.extend_from_slice(&bytes);
                layer.fed = true;
                continue;
            }
            // The layers before this one are drained (and, once the wire
            // ended, checked): nothing more will come.
            if !self.ended {
                return Ok(None);
            }
            if !layer.input.is_empty() {
                return Err(failed(if layer.coding.complete() {
                    format!("{name}: trailing data after the end of the stream")
                } else {
                    format!("{name}: truncated stream")
                }));
            }
            if layer.fed && !layer.coding.complete() {
                return Err(failed(format!("{name}: truncated stream")));
            }
            return Ok(None);
        }
    }
}

enum Coding {
    Gzip(Gzip),
    Deflate(Deflate),
    Brotli(Brotli),
    Zstd(Zstd),
}

impl Coding {
    fn name(&self) -> &'static str {
        match self {
            Coding::Gzip(_) => "gzip",
            Coding::Deflate(_) => "deflate",
            Coding::Brotli(_) => "br",
            Coding::Zstd(_) => "zstd",
        }
    }

    /// Decodes from `input` into `out`: `(consumed, produced)`. `(0, 0)` means
    /// it needs more input (or has ended). Called with empty input too, so a
    /// coding can flush output it holds.
    fn step(&mut self, input: &[u8], out: &mut [u8]) -> Result<(usize, usize), HttpError> {
        match self {
            Coding::Gzip(g) => g.step(input, out),
            Coding::Deflate(d) => d.step(input, out),
            Coding::Brotli(b) => b.step(input, out),
            Coding::Zstd(z) => z.step(input, out),
        }
    }

    /// Whether the stream ended and accepts no further input. gzip takes
    /// another member and zstd another frame, so neither ever has.
    fn ended(&self) -> bool {
        match self {
            Coding::Gzip(_) | Coding::Zstd(_) => false,
            Coding::Deflate(d) => matches!(d, Deflate::Inflating { done: true, .. }),
            Coding::Brotli(b) => b.done,
        }
    }

    /// Whether the stream so far ends at a valid place.
    fn complete(&self) -> bool {
        match self {
            Coding::Gzip(g) => g.complete(),
            Coding::Deflate(d) => matches!(d, Deflate::Inflating { done: true, .. }),
            Coding::Brotli(b) => b.done,
            Coding::Zstd(z) => z.frame_done,
        }
    }
}

/// One `inflate` call: `(consumed, produced, stream_end)`.
fn inflate(
    name: &str,
    state: &mut Decompress,
    input: &[u8],
    out: &mut [u8],
) -> Result<(usize, usize, bool), HttpError> {
    let (before_in, before_out) = (state.total_in(), state.total_out());
    let status = state
        .decompress(input, out, FlushDecompress::None)
        .map_err(|_| failed(format!("{name}: corrupt stream")))?;
    let delta = |after: u64, before: u64| {
        usize::try_from(after - before).map_err(|_| failed(format!("{name}: corrupt stream")))
    };
    Ok((
        delta(state.total_in(), before_in)?,
        delta(state.total_out(), before_out)?,
        status == Status::StreamEnd,
    ))
}

enum GzipPhase {
    Header,
    Body,
    Trailer,
}

struct Gzip {
    phase: GzipPhase,
    inflate: Decompress,
    crc: flate2::Crc,
    /// Complete members so far.
    members: u64,
}

impl Gzip {
    fn new() -> Self {
        Gzip {
            phase: GzipPhase::Header,
            inflate: Decompress::new(false),
            crc: flate2::Crc::new(),
            members: 0,
        }
    }

    fn complete(&self) -> bool {
        matches!(self.phase, GzipPhase::Header) && self.members > 0
    }

    fn step(&mut self, input: &[u8], out: &mut [u8]) -> Result<(usize, usize), HttpError> {
        let mut used = 0;
        loop {
            let rest = input.get(used..).unwrap_or_default();
            match self.phase {
                GzipPhase::Header => {
                    // Zero padding after a member is skipped (zlib/node do).
                    if self.members > 0 {
                        let zeros = rest.iter().take_while(|&&b| b == 0).count();
                        used += zeros;
                        if zeros > 0 {
                            continue;
                        }
                    }
                    if rest.is_empty() {
                        return Ok((used, 0));
                    }
                    let Some(len) = gzip_header_len(rest)? else {
                        if rest.len() > MAX_GZIP_HEADER {
                            return Err(failed("gzip: header too long"));
                        }
                        return Ok((used, 0));
                    };
                    used += len;
                    self.inflate.reset(false);
                    self.crc.reset();
                    self.phase = GzipPhase::Body;
                }
                GzipPhase::Body => {
                    let (consumed, produced, end) = inflate("gzip", &mut self.inflate, rest, out)?;
                    used += consumed;
                    self.crc.update(out.get(..produced).unwrap_or_default());
                    if end {
                        self.phase = GzipPhase::Trailer;
                    }
                    if produced > 0 || !end {
                        return Ok((used, produced));
                    }
                }
                GzipPhase::Trailer => {
                    let Some(trailer) = rest.get(..8) else {
                        return Ok((used, 0));
                    };
                    let word = |at: usize| {
                        trailer
                            .get(at..at + 4)
                            .and_then(|b| <[u8; 4]>::try_from(b).ok())
                            .map_or(0, u32::from_le_bytes)
                    };
                    if word(0) != self.crc.sum() {
                        return Err(failed("gzip: checksum mismatch"));
                    }
                    if word(4) != self.crc.amount() {
                        return Err(failed("gzip: length mismatch"));
                    }
                    used += 8;
                    self.members += 1;
                    self.phase = GzipPhase::Header;
                }
            }
        }
    }
}

/// The length of the gzip member header at the start of `b` (RFC 1952 §2.3),
/// `None` while incomplete. The optional header CRC is skipped, not checked.
fn gzip_header_len(b: &[u8]) -> Result<Option<usize>, HttpError> {
    const FHCRC: u8 = 0x02;
    const FEXTRA: u8 = 0x04;
    const FNAME: u8 = 0x08;
    const FCOMMENT: u8 = 0x10;
    let prefix = [0x1f, 0x8b, 0x08];
    if b.iter().zip(prefix).any(|(&got, want)| got != want) {
        return Err(failed("gzip: invalid header"));
    }
    let Some(&flags) = b.get(3) else {
        return Ok(None);
    };
    if flags & 0xe0 != 0 {
        return Err(failed("gzip: invalid header"));
    }
    let mut at = 10;
    if flags & FEXTRA != 0 {
        let Some(len) = b.get(at..at + 2) else {
            return Ok(None);
        };
        at += 2 + usize::from(u16::from_le_bytes([len[0], len[1]]));
    }
    for flag in [FNAME, FCOMMENT] {
        if flags & flag != 0 {
            let Some(nul) = b.get(at..).and_then(|s| s.iter().position(|&c| c == 0)) else {
                return Ok(None);
            };
            at += nul + 1;
        }
    }
    if flags & FHCRC != 0 {
        at += 2;
    }
    Ok((b.len() >= at).then_some(at))
}

enum Deflate {
    /// Waiting for the two bytes that say zlib or raw.
    Undecided,
    Inflating {
        state: Box<Decompress>,
        done: bool,
    },
}

impl Deflate {
    fn step(&mut self, input: &[u8], out: &mut [u8]) -> Result<(usize, usize), HttpError> {
        loop {
            match self {
                Deflate::Undecided => {
                    let [cmf, flg, ..] = *input else {
                        return Ok((0, 0));
                    };
                    // RFC 1950: method 8, window ≤ 32 KiB, no preset
                    // dictionary, header check divisible by 31.
                    let zlib = cmf & 0x0f == 8
                        && cmf >> 4 <= 7
                        && flg & 0x20 == 0
                        && (u16::from(cmf) << 8 | u16::from(flg)) % 31 == 0;
                    *self = Deflate::Inflating {
                        state: Box::new(Decompress::new(zlib)),
                        done: false,
                    };
                }
                Deflate::Inflating { done: true, .. } => return Ok((0, 0)),
                Deflate::Inflating { state, done } => {
                    let (consumed, produced, end) = inflate("deflate", state, input, out)?;
                    *done = end;
                    return Ok((consumed, produced));
                }
            }
        }
    }
}

type BrotliState = brotli_decompressor::BrotliState<
    brotli_decompressor::StandardAlloc,
    brotli_decompressor::StandardAlloc,
    brotli_decompressor::StandardAlloc,
>;

struct Brotli {
    state: Box<BrotliState>,
    done: bool,
}

impl Brotli {
    fn new() -> Self {
        let alloc = brotli_decompressor::StandardAlloc::default;
        let mut state = Box::new(BrotliState::new(alloc(), alloc(), alloc()));
        // RFC 7932 streams only: the large-window extension (up to 1 GiB of
        // ring buffer) is not a `br` content coding.
        state.large_window = false;
        Brotli { state, done: false }
    }

    fn step(&mut self, input: &[u8], out: &mut [u8]) -> Result<(usize, usize), HttpError> {
        use brotli_decompressor::BrotliResult;
        if self.done {
            return Ok((0, 0));
        }
        let (mut available_in, mut input_offset) = (input.len(), 0);
        let (mut available_out, mut output_offset, mut total) = (out.len(), 0, 0);
        let result = brotli_decompressor::BrotliDecompressStream(
            &mut available_in,
            &mut input_offset,
            input,
            &mut available_out,
            &mut output_offset,
            out,
            &mut total,
            &mut self.state,
        );
        match result {
            BrotliResult::ResultFailure => Err(failed("br: corrupt stream")),
            BrotliResult::ResultSuccess => {
                self.done = true;
                Ok((input_offset, output_offset))
            }
            BrotliResult::NeedsMoreInput | BrotliResult::NeedsMoreOutput => {
                Ok((input_offset, output_offset))
            }
        }
    }
}

struct Zstd {
    state: zstd::stream::raw::Decoder<'static>,
    /// The last frame ended and its output is flushed.
    frame_done: bool,
}

impl Zstd {
    fn new() -> Result<Self, HttpError> {
        Ok(Zstd {
            state: zstd::stream::raw::Decoder::new()
                .map_err(|_| failed("zstd: decoder unavailable"))?,
            frame_done: false,
        })
    }

    fn step(&mut self, input: &[u8], out: &mut [u8]) -> Result<(usize, usize), HttpError> {
        use zstd::stream::raw::{InBuffer, Operation as _, OutBuffer};
        // At a frame boundary with nothing new, there is nothing to flush.
        if self.frame_done && input.is_empty() {
            return Ok((0, 0));
        }
        let mut src = InBuffer::around(input);
        let mut dst = OutBuffer::around(out);
        let hint = self
            .state
            .run(&mut src, &mut dst)
            .map_err(|_| failed("zstd: corrupt stream"))?;
        self.frame_done = hint == 0;
        Ok((src.pos(), dst.pos()))
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::*;

    /// `br("hello brotli")` (node's `zlib`, quality 11).
    const BR_HELLO: &str = "8b058068656c6c6f2062726f746c6903";
    /// The wire as the body reader hands it over, at most one read at a time.
    const WIRE_PIECE: usize = 16 * 1024;
    /// What follows a finished stream in a bomb: decoded through an outer
    /// gzip, the old decoder buffered all of it.
    const ZEROS: usize = 8 * 1024 * 1024;

    fn unhex(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).expect("hex"))
            .collect()
    }

    fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(bytes).expect("gzip");
        e.finish().expect("gzip")
    }

    fn zlib(bytes: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(bytes).expect("zlib");
        e.finish().expect("zlib")
    }

    fn zstd(bytes: &[u8]) -> Vec<u8> {
        zstd::stream::encode_all(bytes, 3).expect("zstd")
    }

    /// `stream` followed by `ZEROS` zero bytes.
    fn then_zeros(mut stream: Vec<u8>) -> Vec<u8> {
        stream.resize(stream.len() + ZEROS, 0);
        stream
    }

    struct Run {
        result: Result<(), HttpError>,
        decoded: Vec<u8>,
        /// Wire bytes pushed before the outcome.
        pushed: usize,
        /// The most input any layer held at once.
        high_water: usize,
    }

    /// Drives a decoder the way `ResponseBody::read_decoded` does: pull until
    /// it needs more, push one wire piece, repeat.
    fn run(encoding: &str, wire: &[u8]) -> Run {
        let mut decoder = for_header(Some(encoding))
            .expect("header")
            .expect("a decoder");
        let mut pieces = wire.chunks(WIRE_PIECE);
        let (mut decoded, mut pushed, mut high_water) = (Vec::new(), 0, 0);
        let result = loop {
            let step = match decoder.pull() {
                Err(e) => Err(e),
                Ok(Some(out)) => {
                    decoded.extend_from_slice(&out);
                    Ok(())
                }
                Ok(None) if decoder.finished() => break Ok(()),
                Ok(None) => {
                    let piece = pieces.next();
                    pushed += piece.map_or(0, <[u8]>::len);
                    decoder.push(piece)
                }
            };
            let held = decoder.layers.iter().map(|l| l.input.len()).max();
            high_water = high_water.max(held.unwrap_or(0));
            if let Err(e) = step {
                break Err(e);
            }
        };
        Run {
            result,
            decoded,
            pushed,
            high_water,
        }
    }

    fn refused(run: &Run, needle: &str) {
        match &run.result {
            Err(HttpError::ContentDecoding(reason)) => {
                assert!(reason.contains(needle), "{reason:?} lacks {needle:?}");
            }
            other => panic!("expected a decoding error naming {needle:?}, got {other:?}"),
        }
    }

    #[test]
    fn bytes_after_a_finished_stream_fail_at_once_with_bounded_buffers() {
        let bombs: Vec<(&str, Vec<u8>, &str)> = vec![
            // Stacked: the outer gzip turns a few KiB of wire into 8 MiB
            // offered to an inner stream that has already ended.
            (
                "deflate, gzip",
                gzip(&then_zeros(zlib(b"hi"))),
                "deflate: trailing data",
            ),
            (
                "br, gzip",
                gzip(&then_zeros(unhex(BR_HELLO))),
                "br: trailing data",
            ),
            (
                "zstd, gzip",
                gzip(&then_zeros(zstd(b"hi"))),
                "zstd: corrupt",
            ),
            // Single: the same shape straight off the wire.
            ("deflate", then_zeros(zlib(b"hi")), "deflate: trailing data"),
            ("br", then_zeros(unhex(BR_HELLO)), "br: trailing data"),
            ("zstd", then_zeros(zstd(b"hi")), "zstd: corrupt"),
            (
                "gzip",
                [gzip(b"hi"), vec![0xff; ZEROS]].concat(),
                "gzip: invalid header",
            ),
        ];
        for (encoding, wire, needle) in &bombs {
            let run = run(encoding, wire);
            refused(&run, needle);
            // Refused within the first wire piece, holding one piece at most.
            assert!(run.pushed <= WIRE_PIECE, "{encoding}: read {}", run.pushed);
            assert!(
                run.high_water <= OUT_CHUNK,
                "{encoding}: held {}",
                run.high_water
            );
        }
    }

    #[test]
    fn zero_padding_after_a_gzip_member_is_skipped_without_buffering() {
        for (encoding, wire) in [
            ("gzip", then_zeros(gzip(b"hi"))),
            ("gzip, gzip", gzip(&then_zeros(gzip(b"hi")))),
        ] {
            let run = run(encoding, &wire);
            assert!(run.result.is_ok(), "{encoding}: {:?}", run.result);
            assert_eq!(run.decoded, b"hi", "{encoding}");
            assert!(
                run.high_water <= OUT_CHUNK,
                "{encoding}: held {}",
                run.high_water
            );
        }
    }

    #[test]
    fn a_stalled_layer_holds_at_most_the_stall_cap_and_one_piece() {
        // A gzip header whose name never ends: legitimately buffered up to
        // its cap, never past it.
        let mut endless = vec![0x1f, 0x8b, 0x08, 0x08, 0, 0, 0, 0, 0, 0x03];
        endless.resize(endless.len() + 4 * MAX_STALLED, b'n');
        for (encoding, wire, piece) in [
            ("gzip", endless.clone(), WIRE_PIECE),
            ("gzip, gzip", gzip(&endless), OUT_CHUNK),
        ] {
            let run = run(encoding, &wire);
            refused(&run, "gzip: header too long");
            assert!(
                run.high_water <= MAX_STALLED + piece,
                "{encoding}: held {}",
                run.high_water
            );
        }
    }

    #[test]
    fn an_unknown_coding_anywhere_turns_decoding_off() {
        for value in ["compress", "gzip, x-weird", "utf-8", "identity, LZMA, br"] {
            assert!(for_header(Some(value)).expect(value).is_none(), "{value}");
        }
        assert!(for_header(Some("gzip, identity")).expect("gzip").is_some());
    }
}
