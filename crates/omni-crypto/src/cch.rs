//! The Claude CLI's billing checksum and `cc_version` suffix.
//!
//! **`cch`.** The JavaScript only writes `cch=00000;` into the billing block;
//! the token is written by the client's runtime (Anthropic's Bun fork) in
//! `fetch`, over the body as it is about to be sent. Read from the 2.1.332
//! native binary and checked against it (2026-11-28): every TUI capture (both
//! legs, first and later turns, tool loops, api.anthropic.com and a local base
//! URL) and 39 synthetic bodies posted through the binary's own `fetch`
//! reproduced. Checked again against the 2.1.333 binary (2026-12-01): those
//! 2.1.332 bodies, posted unchanged, came back with their 2.1.332 tokens; the
//! vectors were then moved to 2.1.333 bodies (`cc_version=2.1.333.8f9`, so
//! the tokens changed) and re-recorded from that runtime (`tests/data/cch.json`,
//! provenance in its `source`), and every 2.1.333 TUI capture reproduces.
//! Checked again against the 2.1.348 binary (2026-12-16): the seed immediates
//! are unchanged and all 11 captured 2.1.348 `/v1/messages` bodies (OAuth,
//! tool loop, API-key, and direct `api.anthropic.com`) reproduce byte for
//! byte; 2.1.348's runtime ignores `--preload` in `BUN_OPTIONS`, so the 39
//! synthetic oracle vectors in `tests/data/cch.json` remain those recorded
//! from the 2.1.333 runtime. The
//! runtime:
//!
//! 1. signs only a request whose URL contains `/v1/messages` and that carries
//!    `anthropic-version` (the codec sends both);
//! 2. finds the **first** `"system":[` in the body and looks for `cch=00000`
//!    within the 300 bytes starting there; without one the body is sent as is.
//!    The codec writes `messages` before `system`, so a `"system":[` in a
//!    client's `tool_use.input` anchors the window, and the real system
//!    block's placeholder then goes out unsigned unless it lies within those
//!    300 bytes. Deliberate: the runtime does exactly that (vector `first
//!    system key in messages, placeholder past its window: not signed`), so
//!    the API receives the same body from the real client;
//! 3. hashes the body *with the placeholder* using xxHash64 seeded
//!    [`CCH_SEED`], skipping the value of every `"model":"…"` string (key and
//!    closing quote are hashed) and every `"fallbacks":[…]`,
//!    `"fallback_credit_token":"…"` and `"max_tokens":<digits>` member together
//!    with one adjoining comma (the following one, else the preceding one);
//! 4. writes the low 20 bits as five lowercase hex digits over `00000`.
//!
//! The skipped members are the ones the API may rewrite when it falls back to
//! another model, so the token survives that rewrite.
//!
//! Transcribed directly, the loop asks for the next member afresh after each
//! one, O(members × body) — seconds for a few hundred kilobytes of
//! `{"max_tokens":1}` in a tool input; here every needle has a forward-only cursor and the `fallbacks`
//! arrays are closed in one pass, so signing is linear with identical output
//! (checked against the quadratic reference on generated bodies).
//!
//! History: until 2026-11-28 this used seed `0x6e52736ac806831e` over the
//! whole body (OmniRoute's reading of an older binary); no capture reproduced
//! it. See `docs/superpowers/specs/2026-11-28-claude-code-2.1.332-fingerprint-design.md`.

use crate::cloak::xxh64;
use memchr::memmem::Finder;
use sha2::{Digest as _, Sha256};
use std::{collections::BTreeMap, sync::OnceLock};

/// xxHash64 seed of the `cch` token, from the 2.1.332 runtime's state
/// initialisation (`v3 = seed`; `v2 = seed + PRIME64_2` is the immediate
/// `0x101840560aff1db7` beside it); both immediates occur once each in 2.1.348 too.
pub const CCH_SEED: u64 = 0x4d65_9218_e32a_3268;
const CCH_MASK: u64 = 0xf_ffff;
pub const CCH_PLACEHOLDER: &str = "00000";
/// Salt of the `cc_version` suffix. Read again from the 2.1.348 binary
/// (2026-12-16) and checked against its capture: `"say hi"` gives `3be`,
/// `"read note.txt"` gives `719`.
const CCV_SALT: &str = "59cf53e54c78";
/// `ANTHROPIC_CLI_VERSION` without an `OMNI_ANTHROPIC_CLI_VERSION` override:
/// the Claude Code release the Anthropic profile presents as. The profile's
/// User-Agent reads this same constant.
pub const DEFAULT_CLI_VERSION: &str = "2.1.348";
pub const BILLING_PREFIX: &str = "x-anthropic-billing-header:";

const SYSTEM_KEY: &[u8] = b"\"system\":[";
const PLACEHOLDER_FIELD: &[u8] = b"cch=00000";
/// [`PLACEHOLDER_FIELD`] up to its value: where a written token sits.
const TOKEN_FIELD: &[u8] = b"cch=";
/// The runtime looks for the placeholder this many bytes from `"system":[`.
const PLACEHOLDER_WINDOW: usize = 300;
const MODEL_KEY: &[u8] = b"\"model\":\"";
const FALLBACKS_KEY: &[u8] = b"\"fallbacks\":[";
const CREDIT_KEY: &[u8] = b"\"fallback_credit_token\":\"";
const MAX_TOKENS_KEY: &[u8] = b"\"max_tokens\":";

static SYSTEM: Needle = Needle::new(SYSTEM_KEY);
static PLACEHOLDER: Needle = Needle::new(PLACEHOLDER_FIELD);
static TOKEN: Needle = Needle::new(TOKEN_FIELD);
static MODEL: Needle = Needle::new(MODEL_KEY);
static FALLBACKS: Needle = Needle::new(FALLBACKS_KEY);
static CREDIT: Needle = Needle::new(CREDIT_KEY);
static MAX_TOKENS: Needle = Needle::new(MAX_TOKENS_KEY);
static QUOTE: Needle = Needle::new(b"\"");

/// A byte string the signer looks for, with its `memmem` searcher built on
/// first use and kept for the process: building one costs more than
/// searching a small body with it.
struct Needle {
    bytes: &'static [u8],
    finder: OnceLock<Finder<'static>>,
}

impl Needle {
    const fn new(bytes: &'static [u8]) -> Self {
        Self {
            bytes,
            finder: OnceLock::new(),
        }
    }
}

/// The first `needle` at or after `from`, through `memchr`'s vectorised
/// search (`memchr` itself for a single byte). Every needle here but the bare
/// quote starts with `"`, which a request body is full of; a scan that
/// stopped at each `"` to compare the rest cost about 3.4 ns/byte over a
/// JSON-dense body (~600 µs for a 180 KB Claude Code request, six cursors'
/// worth), against ~0.2 ns/byte here.
fn find(hay: &[u8], needle: &Needle, from: usize) -> Option<usize> {
    let rest = hay.get(from..)?;
    let at = match needle.bytes {
        [] => None,
        [byte] => memchr::memchr(*byte, rest),
        bytes => needle.finder.get_or_init(|| Finder::new(bytes)).find(rest),
    }?;
    Some(from + at)
}

/// The first occurrence of a needle at or after a position that only moves
/// forward. A cached hit at or past the asked position is still the first
/// one, so every byte is searched once however often the cursor is asked.
struct Cursor<'a> {
    hay: &'a [u8],
    needle: &'static Needle,
    /// Whether an occurrence counts; the search moves past one that does not.
    counts: fn(&[u8], usize) -> bool,
    /// `None` before the first search; then the first counting occurrence at
    /// or after the last searched position.
    hit: Option<Option<usize>>,
    #[cfg(debug_assertions)]
    asked: usize,
}

impl<'a> Cursor<'a> {
    fn new(hay: &'a [u8], needle: &'static Needle, counts: fn(&[u8], usize) -> bool) -> Self {
        Self {
            hay,
            needle,
            counts,
            hit: None,
            #[cfg(debug_assertions)]
            asked: 0,
        }
    }

    fn at_or_after(&mut self, from: usize) -> Option<usize> {
        #[cfg(debug_assertions)]
        {
            debug_assert!(from >= self.asked, "cursor moved backwards");
            self.asked = from;
        }
        match self.hit {
            Some(None) => None,
            Some(Some(hit)) if hit >= from => Some(hit),
            _ => {
                let mut at = from;
                let hit = loop {
                    match find(self.hay, self.needle, at) {
                        Some(key) if !(self.counts)(self.hay, key) => at = key + 1,
                        found => break found,
                    }
                };
                self.hit = Some(hit);
                hit
            }
        }
    }
}

fn always(_: &[u8], _: usize) -> bool {
    true
}

/// The runtime passes over a `"max_tokens":` followed by no digit.
fn has_digits(body: &[u8], key: usize) -> bool {
    body.get(key + MAX_TOKENS_KEY.len())
        .is_some_and(u8::is_ascii_digit)
}

/// A skipped member `[start, end)` widened by one comma: the one after it,
/// else (when the member does not start the search) the one before it.
fn with_comma(body: &[u8], from: usize, start: usize, end: usize) -> (usize, usize) {
    if body.get(end) == Some(&b',') {
        (start, end + 1)
    } else if from < start && body[start - 1] == b',' {
        (start - 1, end)
    } else {
        (start, end)
    }
}

/// Where the runtime's bracket scan stands: outside a string, inside one, or
/// just after a backslash inside one (the next byte is skipped unseen).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Lex {
    Out,
    In,
    Escaped,
}

/// Scans in one lexer state, carrying the `fallbacks` arrays still open in
/// them. Levels are depths in this run's own count; several arrays share a
/// level once runs merge.
struct Run {
    lex: Lex,
    depth: i64,
    open: BTreeMap<i64, Vec<usize>>,
    /// Arrays held, for merging the lighter run into the heavier.
    weight: usize,
}

/// For each `"fallbacks":[` at `keys`, the `]` closing its array as the
/// runtime finds it: a fresh scan from the byte after the `[`, outside a
/// string at depth 1, skipping strings (a backslash skips the next byte),
/// `None` when the body ends first.
///
/// Scanning from every key would cost O(keys × body). Two scans that reach
/// the same byte in the same lexer state read every later byte alike, their
/// depths differing by a constant, so they are merged; with three states at
/// most three runs are alive, and one pass answers every key. A key's scan
/// joins the run already outside a string at its `[`, or starts one.
fn fallback_ends(body: &[u8], keys: &[usize]) -> Vec<Option<usize>> {
    let mut ends = vec![None; keys.len()];
    let mut runs: Vec<Run> = Vec::new();
    let mut next = 0;
    let bracket = |key: usize| key + FALLBACKS_KEY.len() - 1;
    let mut at = 0;
    while next < keys.len() || !runs.is_empty() {
        if runs.is_empty() {
            at = bracket(keys[next]);
        }
        let Some(&byte) = body.get(at) else {
            break;
        };
        let opens = keys.get(next).is_some_and(|&key| bracket(key) == at);
        if opens && !runs.iter().any(|run| run.lex == Lex::Out) {
            runs.push(Run {
                lex: Lex::Out,
                depth: 0,
                open: BTreeMap::new(),
                weight: 0,
            });
        }
        for run in &mut runs {
            run.lex = match (run.lex, byte) {
                (Lex::Out, b'"') | (Lex::Escaped, _) => Lex::In,
                (Lex::Out, b'[') => {
                    run.depth += 1;
                    if opens {
                        run.open.entry(run.depth).or_default().push(next);
                        run.weight += 1;
                    }
                    Lex::Out
                }
                (Lex::Out, b']') => {
                    if let Some(level) = run.open.last_entry()
                        && *level.key() == run.depth
                    {
                        for key in level.remove() {
                            ends[key] = Some(at);
                            run.weight -= 1;
                        }
                    }
                    run.depth -= 1;
                    Lex::Out
                }
                (Lex::In, b'"') => Lex::Out,
                (Lex::In, b'\\') => Lex::Escaped,
                (lex, _) => lex,
            };
        }
        if opens {
            next += 1;
        }
        runs.retain(|run| run.weight > 0);
        merge_runs(&mut runs);
        at += 1;
    }
    ends
}

/// Merges runs in the same lexer state, aligning their open levels from the
/// top: the next `]` closes the innermost level of both.
fn merge_runs(runs: &mut Vec<Run>) {
    let mut i = 0;
    while i < runs.len() {
        let Some(j) = (i + 1..runs.len()).find(|&j| runs[j].lex == runs[i].lex) else {
            i += 1;
            continue;
        };
        let mut light = runs.swap_remove(j);
        if light.weight > runs[i].weight {
            std::mem::swap(&mut light, &mut runs[i]);
        }
        let heavy = &mut runs[i];
        let shift = heavy.depth - light.depth;
        for (level, keys) in light.open {
            heavy.open.entry(level + shift).or_default().extend(keys);
        }
        heavy.weight += light.weight;
    }
}

/// The skipped members of one body, asked in order of a position that only
/// moves forward.
struct Members<'a> {
    body: &'a [u8],
    /// Every `"fallbacks":[` with its array's end, and the first not yet
    /// passed.
    fallbacks: Vec<(usize, Option<usize>)>,
    next_fallback: usize,
    credits: Cursor<'a>,
    credit_quotes: Cursor<'a>,
    max_tokens: Cursor<'a>,
}

impl<'a> Members<'a> {
    fn new(body: &'a [u8]) -> Self {
        let mut keys = Vec::new();
        let mut at = 0;
        while let Some(key) = find(body, &FALLBACKS, at) {
            keys.push(key);
            at = key + FALLBACKS_KEY.len();
        }
        let ends = fallback_ends(body, &keys);
        Self {
            body,
            fallbacks: keys.into_iter().zip(ends).collect(),
            next_fallback: 0,
            credits: Cursor::new(body, &CREDIT, always),
            credit_quotes: Cursor::new(body, &QUOTE, always),
            max_tokens: Cursor::new(body, &MAX_TOKENS, has_digits),
        }
    }

    /// The earliest skipped member at or after `from`. Each kind offers only
    /// its first occurrence: a `fallbacks` array or credit token left open
    /// hides a later one of its kind, as in the runtime.
    fn first_at_or_after(&mut self, from: usize) -> Option<(usize, usize)> {
        let body = self.body;
        let mut best: Option<(usize, usize)> = None;
        let mut take = |span: (usize, usize)| {
            if best.is_none_or(|b| span.0 < b.0) {
                best = Some(span);
            }
        };
        while self
            .fallbacks
            .get(self.next_fallback)
            .is_some_and(|&(key, _)| key < from)
        {
            self.next_fallback += 1;
        }
        if let Some(&(key, Some(close))) = self.fallbacks.get(self.next_fallback) {
            take(with_comma(body, from, key, close + 1));
        }
        if let Some(key) = self.credits.at_or_after(from)
            && let Some(quote) = self.credit_quotes.at_or_after(key + CREDIT_KEY.len())
        {
            take(with_comma(body, from, key, quote + 1));
        }
        if let Some(key) = self.max_tokens.at_or_after(from) {
            let digits = key + MAX_TOKENS_KEY.len();
            let end = digits
                + body[digits..]
                    .iter()
                    .take_while(|b| b.is_ascii_digit())
                    .count();
            take(with_comma(body, from, key, end));
        }
        best
    }
}

/// The bytes the token covers: the body minus `model` values and the
/// skipped members.
///
/// Linear in the body: every needle is found through a forward-only cursor
/// and the `fallbacks` arrays are closed in one pass ([`fallback_ends`]).
fn covered(body: &[u8]) -> Vec<u8> {
    let mut members = Members::new(body);
    let mut models = Cursor::new(body, &MODEL, always);
    let mut model_quotes = Cursor::new(body, &QUOTE, always);
    let mut out = Vec::with_capacity(body.len());
    let mut at = 0;
    let mut member = members.first_at_or_after(0);
    loop {
        let model = models.at_or_after(at);
        if let Some((start, end)) = member
            && model.is_none_or(|m| m > start)
        {
            out.extend_from_slice(&body[at..start.max(at)]);
            at = end.max(at);
            member = members.first_at_or_after(at);
            continue;
        }
        let Some(model) = model else {
            break;
        };
        let value = model + MODEL_KEY.len();
        let Some(quote) = model_quotes.at_or_after(value) else {
            break;
        };
        out.extend_from_slice(&body[at..value]);
        at = quote;
    }
    out.extend_from_slice(&body[at..]);
    out
}

/// The token for a body that carries the placeholder, as five lowercase hex
/// digits.
pub fn compute(body: &str) -> String {
    format!(
        "{:05x}",
        xxh64(&covered(body.as_bytes()), CCH_SEED) & CCH_MASK
    )
}

/// What the client's runtime puts on the wire for `json`: the placeholder in
/// the first `"system":[`'s 300-byte window replaced by [`compute`] over the
/// body *containing* it (both are five characters, so the hashed bytes are
/// the bytes sent), or the body unchanged when that window holds none — a
/// `cch=00000` quoted in a message before the system block keeps its text.
pub fn sign_anthropic_body(json: &str) -> String {
    let body = json.as_bytes();
    let Some(system) = find(body, &SYSTEM, 0) else {
        return json.to_owned();
    };
    let window = &body[system..body.len().min(system + PLACEHOLDER_WINDOW)];
    let Some(at) = find(window, &PLACEHOLDER, 0).map(|at| system + at + 4) else {
        return json.to_owned();
    };
    let token = compute(json);
    let mut out = String::with_capacity(json.len());
    out.push_str(&json[..at]);
    out.push_str(&token);
    out.push_str(&json[at + CCH_PLACEHOLDER.len()..]);
    out
}

/// The body [`sign_anthropic_body`] was given, when `json` is a body it
/// signed: the token it wrote turned back into the placeholder. `None` when
/// `json` carries no token valid for its own bytes (a body the runtime sent
/// unchanged, or one rewritten after signing), so a caller can never sign a
/// body the runtime would not have.
///
/// The token sits where the placeholder did: the first `cch=` + five
/// lowercase hex digits inside the first `"system":[`'s window whose value
/// [`compute`] reproduces over the body with the placeholder back. An earlier
/// `cch=00000` there would have been the one signed, so meeting one first
/// means the body is not a signed one. Each candidate costs one hash; the
/// 300-byte window bounds them.
pub fn unseal_anthropic_body(json: &str) -> Option<String> {
    let body = json.as_bytes();
    let system = find(body, &SYSTEM, 0)?;
    let window = &body[system..body.len().min(system + PLACEHOLDER_WINDOW)];
    let mut from = 0;
    while let Some(found) = find(window, &TOKEN, from) {
        let token = window.get(found + 4..found + 4 + CCH_PLACEHOLDER.len())?;
        if token
            .iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
        {
            let at = system + found + 4;
            let mut open = String::with_capacity(json.len());
            open.push_str(&json[..at]);
            open.push_str(CCH_PLACEHOLDER);
            open.push_str(&json[at + CCH_PLACEHOLDER.len()..]);
            if compute(&open).as_bytes() == token {
                return Some(open);
            }
            if token == CCH_PLACEHOLDER.as_bytes() {
                return None;
            }
        }
        from = found + 1;
    }
    None
}

/// The three hex digits after the version in `cc_version`.
///
/// The CLI picks the first user message's characters at 4, 7 and 20 —
/// **UTF-16 code units**, as JS string indexing gives them, with `"0"` where
/// the text is shorter — then hashes salt + picks + version with SHA-256. A
/// lone surrogate picked out of a pair is encoded as U+FFFD, as `TextEncoder`
/// does.
pub fn cc_version_suffix(first_user_text: &[u16], cli_version: &str) -> String {
    let mut seed = String::with_capacity(CCV_SALT.len() + 12 + cli_version.len());
    seed.push_str(CCV_SALT);
    // JS joins the picked code units before UTF-8 encoding. Adjacent picks
    // can therefore form a surrogate pair even when separated in the source.
    let picked = [4usize, 7, 20].map(|index| {
        first_user_text
            .get(index)
            .copied()
            .unwrap_or(u16::from(b'0'))
    });
    seed.push_str(&String::from_utf16_lossy(&picked));
    seed.push_str(cli_version);
    let digest = Sha256::digest(seed.as_bytes());
    crate::hex_lower(&digest[..2])[..3].to_owned()
}

/// The algorithm as first written from the runtime's loop: every member asked
/// afresh from the current position, O(members × body). Kept as the reference
/// the linear [`covered`] is compared against.
#[cfg(test)]
mod reference {
    use super::{CREDIT_KEY, FALLBACKS_KEY, MAX_TOKENS_KEY, MODEL_KEY};

    pub(super) fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
        hay.get(from..)?
            .windows(needle.len())
            .position(|w| w == needle)
            .map(|at| at + from)
    }

    /// A skipped member `[start, end)` widened by one comma: the one after it,
    /// else (when the member does not start the search) the one before it.
    fn with_comma(body: &[u8], from: usize, start: usize, end: usize) -> (usize, usize) {
        if body.get(end) == Some(&b',') {
            (start, end + 1)
        } else if from < start && body[start - 1] == b',' {
            (start - 1, end)
        } else {
            (start, end)
        }
    }

    /// The `]` closing the array whose `[` precedes `at`, skipping strings the
    /// way the runtime does (a backslash skips the next byte).
    pub(super) fn array_end(body: &[u8], mut at: usize) -> Option<usize> {
        let mut depth = 1usize;
        let mut in_string = false;
        while at < body.len() {
            let c = body[at];
            if in_string {
                match c {
                    b'"' => in_string = false,
                    b'\\' => {
                        // The escaped byte is skipped unseen; a quote or backslash
                        // right after it is read as the next byte.
                        loop {
                            if at + 1 >= body.len() {
                                break;
                            }
                            at += 2;
                            match body.get(at) {
                                None => return None,
                                Some(b'\\') => continue,
                                Some(b'"') => in_string = false,
                                Some(_) => {}
                            }
                            break;
                        }
                    }
                    _ => {}
                }
            } else {
                match c {
                    b'"' => in_string = true,
                    b'[' => depth += 1,
                    b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(at);
                        }
                    }
                    _ => {}
                }
            }
            at += 1;
        }
        None
    }

    /// The earliest skipped member at or after `from`.
    fn skipped_member(body: &[u8], from: usize) -> Option<(usize, usize)> {
        let len = body.len();
        let mut best: Option<(usize, usize)> = None;
        let mut take = |span: (usize, usize)| {
            if best.is_none_or(|b| span.0 < b.0) {
                best = Some(span);
            }
        };
        if len - from > FALLBACKS_KEY.len() - 1
            && let Some(key) = find(body, FALLBACKS_KEY, from)
            && key + FALLBACKS_KEY.len() < len
            && let Some(close) = array_end(body, key + FALLBACKS_KEY.len())
        {
            take(with_comma(body, from, key, close + 1));
        }
        if len - from >= CREDIT_KEY.len()
            && let Some(key) = find(body, CREDIT_KEY, from)
            && let Some(quote) = find(body, b"\"", key + CREDIT_KEY.len())
        {
            take(with_comma(body, from, key, quote + 1));
        }
        let mut at = from;
        while len - at >= MAX_TOKENS_KEY.len() {
            let Some(key) = find(body, MAX_TOKENS_KEY, at) else {
                break;
            };
            let digits = key + MAX_TOKENS_KEY.len();
            if digits >= len {
                break;
            }
            let end = digits
                + body[digits..]
                    .iter()
                    .take_while(|b| b.is_ascii_digit())
                    .count();
            if end == digits {
                at = digits;
                continue;
            }
            take(if end < len {
                with_comma(body, from, key, end)
            } else if from < key && body[key - 1] == b',' {
                (key - 1, end)
            } else {
                (key, end)
            });
            break;
        }
        best
    }

    /// The bytes the token covers: the body minus `model` values and the
    /// skipped members.
    pub(super) fn covered(body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(body.len());
        let mut at = 0;
        let mut member = skipped_member(body, 0);
        loop {
            let model = find(body, MODEL_KEY, at);
            if let Some((start, end)) = member
                && model.is_none_or(|m| m > start)
            {
                out.extend_from_slice(&body[at..start.max(at)]);
                at = end.max(at);
                member = skipped_member(body, at);
                continue;
            }
            let Some(model) = model else {
                break;
            };
            let value = model + MODEL_KEY.len();
            let Some(quote) = find(body, b"\"", value) else {
                break;
            };
            out.extend_from_slice(&body[at..value]);
            at = quote;
        }
        out.extend_from_slice(&body[at..]);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CREDIT, FALLBACKS, FALLBACKS_KEY, MAX_TOKENS, MODEL, Needle, PLACEHOLDER, QUOTE, SYSTEM,
        TOKEN, covered, fallback_ends, find, reference, sign_anthropic_body, unseal_anthropic_body,
    };

    /// Unsealing gives back exactly what was signed; a body the runtime left
    /// unchanged, or one whose bytes moved after signing, has no seal.
    #[test]
    fn unsealing_inverts_signing_and_refuses_what_was_not_signed() {
        let body = r#"{"messages":[{"content":"cch=12345;"}],"system":[{"text":"cch=abcde; cch=00000;"}]}"#;
        let signed = sign_anthropic_body(body);
        assert_ne!(signed, body);
        assert_eq!(unseal_anthropic_body(&signed).as_deref(), Some(body));
        assert_eq!(sign_anthropic_body(body), signed);
        for unsigned in [
            "",
            body,
            r#"{"system":[{"text":"x"}]}"#,
            r#"{"system":[{"text":"cch=00000; cch=abcde;"}]}"#,
        ] {
            assert_eq!(unseal_anthropic_body(unsigned), None, "{unsigned}");
        }
        let moved = signed.replace("12345", "1234");
        assert_eq!(unseal_anthropic_body(&moved), None);
    }

    #[test]
    fn a_body_without_a_system_window_placeholder_is_sent_unchanged() {
        for body in [
            "",
            "cch=00000;",
            r#"{"messages":[{"content":"cch=00000;"}]}"#,
            r#"{"system":[{"text":"x"}]}"#,
        ] {
            assert_eq!(sign_anthropic_body(body), body);
        }
    }

    #[test]
    fn only_the_window_placeholder_is_replaced() {
        let body = r#"{"messages":[{"content":"cch=00000;"}],"system":[{"text":"cch=00000;"}]}"#;
        let signed = sign_anthropic_body(body);
        assert!(
            signed.starts_with(r#"{"messages":[{"content":"cch=00000;"}],"system":[{"text":"cch="#)
        );
        assert!(!signed.ends_with(r#"cch=00000;"}]}"#));
        assert_eq!(signed.len(), body.len());
    }

    /// The codec writes `messages` before `system`, so a client's
    /// `tool_use.input` holding a `"system":[` anchors the window. The runtime
    /// does the same (vector `first system key in messages, placeholder past
    /// its window: not signed`): the placeholder goes out as written.
    #[test]
    fn a_system_array_in_a_tool_input_anchors_the_window_as_in_the_runtime() {
        let body = |input: &str| {
            format!(
                r#"{{"model":"claude-opus-5-5","messages":[{{"role":"assistant","content":[{{"type":"tool_use","id":"t","name":"n","input":{input}}}]}}],"system":[{{"type":"text","text":"x-anthropic-billing-header: cc_version=2.1.332.0b8; cc_entrypoint=cli; cch=00000;"}}],"max_tokens":128000,"stream":true}}"#
            )
        };
        let far = body(&format!(r#"{{"system":["{}"]}}"#, "p".repeat(300)));
        assert_eq!(sign_anthropic_body(&far), far);
        let near = body(r#"{"system":["x"]}"#);
        assert_ne!(sign_anthropic_body(&near), near);
    }

    /// xorshift64*: deterministic bodies without a dependency.
    struct Rng(u64);

    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            let x = self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 32;
            usize::try_from(x).expect("32 bits") % n
        }

        fn pick<'s>(&mut self, from: &[&'s str]) -> &'s str {
            from[self.below(from.len())]
        }
    }

    /// Needles whole and cut short, string and bracket syntax, escapes,
    /// digits and non-ASCII text, concatenated at random: needles land
    /// adjacent, nested, inside strings, at object ends and at the body's end.
    const FRAGMENTS: &[&str] = &[
        r#""model":""#,
        r#""model":"m""#,
        r#""model":"#,
        r#""max_tokens":"#,
        r#""max_tokens":""#,
        r#",{"max_tokens":1}"#,
        r#","max_tokens":64000,"#,
        r#""fallbacks":["#,
        r#""fallbacks":[]"#,
        r#""fallbacks":"#,
        r#""fallback_credit_token":""#,
        r#""fallback_credit_token":"t""#,
        r#""system":["#,
        "cch=00000",
        "\"",
        "\\",
        "\\\"",
        "\\\\",
        "[",
        "]",
        "{",
        "}",
        ",",
        ",,",
        ":",
        "0",
        "128000",
        "x",
        "é",
        "日本",
        "😀",
        " ",
    ];

    fn soup(rng: &mut Rng, fragments: &[&str]) -> String {
        let n = rng.below(80);
        (0..n).map(|_| rng.pick(fragments)).collect()
    }

    const KEYS: &[&str] = &[
        "model",
        "max_tokens",
        "fallbacks",
        "fallback_credit_token",
        "system",
        "input",
        "text",
        "max_tokens2",
    ];

    /// JSON-shaped bodies: members named like the skipped ones carrying
    /// values of every kind, at every depth and position.
    fn value(rng: &mut Rng, depth: usize, out: &mut String) {
        match rng.below(if depth > 4 { 3 } else { 5 }) {
            0 => {
                out.push('"');
                for _ in 0..rng.below(6) {
                    out.push_str(rng.pick(&[
                        "a",
                        "\\\"",
                        "\\\\",
                        "]",
                        "[",
                        "é",
                        "😀",
                        r#"\"model\":\""#,
                        "cch=00000",
                        ",",
                    ]));
                }
                out.push('"');
            }
            1 => out.push_str(rng.pick(&["0", "7", "128000", "-1", "1.5", "true", "null"])),
            2 => out.push_str(rng.pick(&["[]", "{}", r#""""#])),
            3 => {
                out.push('[');
                for i in 0..rng.below(4) {
                    if i > 0 {
                        out.push(',');
                    }
                    value(rng, depth + 1, out);
                }
                out.push(']');
            }
            _ => {
                out.push('{');
                for i in 0..rng.below(5) {
                    if i > 0 {
                        out.push(',');
                    }
                    out.push('"');
                    out.push_str(rng.pick(KEYS));
                    out.push_str("\":");
                    value(rng, depth + 1, out);
                }
                out.push('}');
            }
        }
    }

    #[test]
    fn find_matches_the_reference() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let escaped_quote = Needle::new(b"\\\"");
        let backslash = Needle::new(b"\\");
        let needles = [
            &QUOTE,
            &MODEL,
            &FALLBACKS,
            &PLACEHOLDER,
            &TOKEN,
            &SYSTEM,
            &CREDIT,
            &MAX_TOKENS,
            &escaped_quote,
            &backslash,
        ];
        assert_eq!(find(b"abc", &Needle::new(b""), 0), None);
        for _ in 0..5_000 {
            let body = soup(&mut rng, FRAGMENTS);
            let body = body.as_bytes();
            for needle in needles {
                for from in 0..=body.len() + 1 {
                    assert_eq!(
                        find(body, needle, from),
                        reference::find(body, needle.bytes, from),
                        "{:?} {from}",
                        String::from_utf8_lossy(body)
                    );
                }
            }
        }
    }

    #[test]
    fn fallback_ends_match_a_scan_from_every_key() {
        let mut rng = Rng(0x0123_4567_89ab_cdef);
        let dense: &[&str] = &[
            r#""fallbacks":["#,
            r#""fallbacks":[]"#,
            "\"",
            "\\",
            "\\\"",
            "[",
            "]",
            "]]",
            ",",
            "x",
        ];
        for round in 0..20_000 {
            let body = soup(&mut rng, if round % 2 == 0 { dense } else { FRAGMENTS });
            let body = body.as_bytes();
            let mut keys = Vec::new();
            let mut at = 0;
            while let Some(key) = find(body, &FALLBACKS, at) {
                keys.push(key);
                at = key + FALLBACKS_KEY.len();
            }
            let expected: Vec<_> = keys
                .iter()
                .map(|&key| reference::array_end(body, key + FALLBACKS_KEY.len()))
                .collect();
            assert_eq!(
                fallback_ends(body, &keys),
                expected,
                "{:?}",
                String::from_utf8_lossy(body)
            );
        }
    }

    #[test]
    fn covered_matches_the_reference_on_generated_bodies() {
        let mut rng = Rng(0xdead_beef_cafe_f00d);
        for round in 0..40_000 {
            let body = if round % 2 == 0 {
                soup(&mut rng, FRAGMENTS)
            } else {
                let mut body = String::new();
                value(&mut rng, 0, &mut body);
                body
            };
            assert_eq!(
                covered(body.as_bytes()),
                reference::covered(body.as_bytes()),
                "{body:?}"
            );
        }
    }
}
