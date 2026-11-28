//! Response `Content-Encoding` decoding in the shared transport, against raw
//! local sockets: every coding, stacked codings, incremental decoding of a
//! chunked compressed SSE stream, clean failures for truncated, corrupt and
//! trailing-data bodies (trailing data refused at once, stacked or not),
//! unknown encodings passed through raw, and the buffered-read cap measured on
//! decoded bytes.

use std::io::Write as _;
use std::time::Duration;

use omni_providers::http::{Client, HttpError, HttpRequest, HttpResponse};
use omni_providers::sse::{SseMessage, SseParser};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

/// Brotli fixtures (node's `zlib`, quality 11): a stream flushed after its
/// first event, its remainder, `br(gzip("stacked body"))`, `br("hello
/// brotli")`, and 64 MiB of zeros in 54 bytes.
const BR_FIRST: &str = "0b0580646174613a206f6e650a0a";
const BR_REST: &str = "a100805f5ae18dee4e11a24a04600b";
const BR_OF_GZIP: &str = "8b0f801f8b08000000000002032b2e494cce4e4d5148ca4fa904007c0f76c10c00000003";
const BR_HELLO: &str = "8b058068656c6c6f2062726f746c6903";
const BR_ZEROS_64MIB: &str = "cfffff7ff82700e2b14020f7fe9ffffffff04f00c4610180eefd3fffffffe19f0088c32200ddfb7ffeffffc33f0110870500baf7ff03";

const EVENTS: &str = "data: one\n\ndata: two\n\n";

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

fn raw_deflate(bytes: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(bytes).expect("deflate");
    e.finish().expect("deflate")
}

fn zstd(bytes: &[u8]) -> Vec<u8> {
    zstd::stream::encode_all(bytes, 3).expect("zstd")
}

/// `EVENTS` under `coding`, split after the first event was flushed.
fn flushed_events(coding: &str) -> (Vec<u8>, Vec<u8>) {
    let (first, second) = EVENTS.split_at("data: one\n\n".len());
    macro_rules! flushed {
        ($encoder:expr) => {{
            let mut e = $encoder;
            e.write_all(first.as_bytes()).expect("write");
            e.flush().expect("flush");
            let head = e.get_ref().clone();
            e.write_all(second.as_bytes()).expect("write");
            let whole = e.finish().expect("finish");
            (head.clone(), whole[head.len()..].to_vec())
        }};
    }
    let level = flate2::Compression::default();
    match coding {
        "gzip" => flushed!(flate2::write::GzEncoder::new(Vec::new(), level)),
        "deflate" => flushed!(flate2::write::ZlibEncoder::new(Vec::new(), level)),
        "zstd" => flushed!(zstd::stream::write::Encoder::new(Vec::new(), 3).expect("zstd")),
        "br" => (unhex(BR_FIRST), unhex(BR_REST)),
        other => panic!("{other}"),
    }
}

enum Step {
    Send(Vec<u8>),
    /// Wait until the test releases the server.
    Gate(oneshot::Receiver<()>),
}

/// One connection: reads the request head, plays `script`, then holds the
/// socket open until the client closes it.
async fn serve(script: Vec<Step>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    tokio::spawn(async move {
        let Ok((mut sock, _)) = listener.accept().await else {
            return;
        };
        let mut buf = Vec::new();
        while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
            let mut chunk = [0u8; 4096];
            match sock.read(&mut chunk).await {
                Ok(0) | Err(_) => return,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
            }
        }
        for step in script {
            match step {
                Step::Send(bytes) => {
                    if sock.write_all(&bytes).await.is_err() {
                        return;
                    }
                    sock.flush().await.ok();
                }
                Step::Gate(rx) => {
                    rx.await.ok();
                }
            }
        }
        let mut sink = [0u8; 1024];
        while matches!(sock.read(&mut sink).await, Ok(n) if n > 0) {}
    });
    port
}

fn sized(status: &str, encoding: &str, body: &[u8]) -> Vec<u8> {
    let mut out = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Encoding: {encoding}\r\n\
         Content-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    out.extend_from_slice(body);
    out
}

fn chunk(bytes: &[u8]) -> Vec<u8> {
    let mut out = format!("{:x}\r\n", bytes.len()).into_bytes();
    out.extend_from_slice(bytes);
    out.extend_from_slice(b"\r\n");
    out
}

fn get(port: u16) -> HttpRequest {
    HttpRequest {
        provider: "custom".into(),
        url: format!("http://127.0.0.1:{port}/"),
        method: "GET".into(),
        headers: Vec::new(),
        body: String::new(),
        body_encoding: None,
        request_id: None,
    }
}

async fn fetch(client: &Client, response: Vec<u8>) -> HttpResponse {
    let port = serve(vec![Step::Send(response)]).await;
    client.send(get(port)).await.expect("send")
}

async fn read_all(res: &mut HttpResponse) -> Result<Vec<u8>, HttpError> {
    let mut all = Vec::new();
    while let Some(chunk) = res.body.next_chunk().await {
        all.extend_from_slice(&chunk?);
    }
    Ok(all)
}

fn decoding_error(result: Result<impl std::fmt::Debug, HttpError>, needle: &str) {
    match result {
        Err(HttpError::ContentDecoding(reason)) => {
            assert!(reason.contains(needle), "{reason:?} lacks {needle:?}");
        }
        other => panic!("expected a decoding error naming {needle:?}, got {other:?}"),
    }
}

#[tokio::test]
async fn every_coding_decodes_and_the_headers_stop_claiming_it() {
    let plain = b"the quick brown fox jumps over the lazy dog".repeat(50);
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("gzip", gzip(&plain)),
        ("x-gzip", gzip(&plain)),
        ("GZip", gzip(&plain)),
        ("deflate", zlib(&plain)),
        ("deflate", raw_deflate(&plain)),
        ("br", unhex(BR_HELLO)),
        ("zstd", zstd(&plain)),
        (" ZSTD ", zstd(&plain)),
    ];
    for (encoding, body) in cases {
        let client = Client::new();
        let mut res = fetch(&client, sized("200 OK", encoding, &body)).await;
        assert_eq!(res.headers.get("content-encoding"), None, "{encoding}");
        assert_eq!(res.headers.get("content-length"), None, "{encoding}");
        assert_eq!(
            res.headers.get("content-type").as_deref(),
            Some("text/plain")
        );
        let decoded = read_all(&mut res).await.expect(encoding);
        let want: &[u8] = if encoding == "br" {
            b"hello brotli"
        } else {
            &plain
        };
        assert_eq!(decoded, want, "{encoding}");
        // A body read to its end returns the connection to the pool.
        assert_eq!(client.idle_connections(), 1, "{encoding}");
    }
}

#[tokio::test]
async fn stacked_codings_are_undone_last_first() {
    let cases: Vec<(&str, Vec<u8>, &[u8])> = vec![
        ("gzip, br", unhex(BR_OF_GZIP), b"stacked body"),
        ("deflate,gzip", gzip(&zlib(b"two layers")), b"two layers"),
        ("gzip, zstd", zstd(&gzip(b"zstd outside")), b"zstd outside"),
        (
            "identity, gzip, identity",
            gzip(b"identity skipped"),
            b"identity skipped",
        ),
    ];
    for (encoding, body, want) in cases {
        let mut res = fetch(&Client::new(), sized("200 OK", encoding, &body)).await;
        assert_eq!(res.headers.get("content-encoding"), None, "{encoding}");
        assert_eq!(
            read_all(&mut res).await.expect(encoding),
            want,
            "{encoding}"
        );
    }
}

#[tokio::test]
async fn identity_and_absent_codings_are_untouched() {
    let compressed = gzip(b"left alone");
    let mut res = fetch(&Client::new(), sized("200 OK", "identity", &compressed)).await;
    assert_eq!(
        res.headers.get("content-encoding").as_deref(),
        Some("identity")
    );
    let length = compressed.len().to_string();
    assert_eq!(res.headers.get("content-length"), Some(length.clone()));
    assert_eq!(read_all(&mut res).await.expect("identity"), compressed);

    let mut plain = format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n").into_bytes();
    plain.extend_from_slice(&compressed);
    let mut res = fetch(&Client::new(), plain).await;
    assert_eq!(res.headers.get("content-length"), Some(length));
    assert_eq!(read_all(&mut res).await.expect("absent"), compressed);
}

#[tokio::test]
async fn a_compressed_chunked_stream_decodes_as_it_arrives() {
    for coding in ["gzip", "deflate", "br", "zstd"] {
        let (first, rest) = flushed_events(coding);
        let (release, gate) = oneshot::channel();
        let mut script = vec![Step::Send(
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\
                 Content-Encoding: {coding}\r\nTransfer-Encoding: chunked\r\n\r\n"
            )
            .into_bytes(),
        )];
        // The first event in three-byte chunks, each its own write.
        script.extend(first.chunks(3).map(|piece| Step::Send(chunk(piece))));
        script.push(Step::Gate(gate));
        script.push(Step::Send(chunk(&rest)));
        script.push(Step::Send(b"0\r\n\r\n".to_vec()));
        let port = serve(script).await;
        let mut res = Client::new().send(get(port)).await.expect(coding);

        // The server is parked until the first event is observed: a decoder
        // that waited for the end of the body would never deliver it.
        let mut parser = SseParser::new();
        let mut messages: Vec<SseMessage> = Vec::new();
        while messages.is_empty() {
            let next = tokio::time::timeout(Duration::from_secs(5), res.body.next_chunk())
                .await
                .unwrap_or_else(|_| panic!("{coding}: first event not decoded incrementally"));
            let piece = next.expect("open").expect(coding);
            parser.push(&piece, &mut messages).expect("sse");
        }
        assert_eq!(messages[0].data, "one", "{coding}");
        release.send(()).expect("release");
        while let Some(piece) = res.body.next_chunk().await {
            parser
                .push(&piece.expect(coding), &mut messages)
                .expect("sse");
        }
        let data: Vec<_> = messages.iter().map(|m| m.data.as_str()).collect();
        assert_eq!(data, ["one", "two"], "{coding}");
    }
}

#[tokio::test]
async fn truncated_corrupt_and_trailing_bodies_fail_cleanly() {
    let whole = gzip(b"some text that is long enough to matter");
    let truncated = whole[..whole.len() - 4].to_vec();
    let mut bad_crc = whole.clone();
    let at = bad_crc.len() - 8;
    bad_crc[at] ^= 0xff;
    let mut br_trailing = unhex(BR_HELLO);
    br_trailing.extend_from_slice(b"xx");
    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        ("gzip", truncated, "gzip: truncated"),
        ("gzip", bad_crc, "gzip: checksum mismatch"),
        ("gzip", b"not gzip at all".to_vec(), "gzip: invalid header"),
        (
            "deflate",
            b"\x78\x9c\xff\xff\xff\xff".to_vec(),
            "deflate: corrupt",
        ),
        ("deflate", zlib(b"abc")[..4].to_vec(), "deflate: truncated"),
        ("br", b"\xff\xff\xff\xff\xff\xff".to_vec(), "br: corrupt"),
        ("br", br_trailing, "br: trailing data"),
        ("zstd", b"definitely not zstd".to_vec(), "zstd: corrupt"),
        (
            "zstd",
            zstd(b"cut short, cut short")[..12].to_vec(),
            "zstd: truncated",
        ),
    ];
    for (encoding, body, needle) in cases {
        let client = Client::new();
        let res = fetch(&client, sized("200 OK", encoding, &body)).await;
        decoding_error(res.body.text().await, needle);
        // A failed body's connection is closed, never pooled.
        assert_eq!(client.idle_connections(), 0, "{needle}");
    }

    // Streamed: the framing ends cleanly with the coding mid-stream.
    let (first, _) = flushed_events("gzip");
    let mut response = b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\n\
                         Transfer-Encoding: chunked\r\n\r\n"
        .to_vec();
    response.extend(chunk(&first));
    response.extend_from_slice(b"0\r\n\r\n");
    let mut res = fetch(&Client::new(), response).await;
    let piece = res
        .body
        .next_chunk()
        .await
        .expect("event")
        .expect("decoded");
    assert_eq!(&piece[..], b"data: one\n\n");
    decoding_error(
        res.body.next_chunk().await.expect("an error, not the end"),
        "gzip: truncated",
    );
    assert!(res.body.next_chunk().await.is_none());
}

#[tokio::test]
async fn an_unknown_coding_turns_decoding_off_and_the_body_reads_raw() {
    let compressed = gzip(b"still compressed");
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("compress", b"x".to_vec()),
        ("utf-8", b"plain text, mislabelled".to_vec()),
        // Anywhere in the list: the known codings are not undone either.
        ("gzip, LZMA", compressed.clone()),
        ("x-weird, gzip", compressed),
    ];
    for (encoding, body) in cases {
        let client = Client::new();
        let mut res = fetch(&client, sized("200 OK", encoding, &body)).await;
        assert_eq!(res.status, 200, "{encoding}");
        // The headers stay as received: nothing was decoded.
        assert_eq!(
            res.headers.get("content-encoding").as_deref(),
            Some(encoding),
        );
        assert_eq!(
            res.headers.get("content-length"),
            Some(body.len().to_string())
        );
        assert_eq!(
            read_all(&mut res).await.expect(encoding),
            body,
            "{encoding}"
        );
        assert_eq!(client.idle_connections(), 1, "{encoding}");
    }

    let res = fetch(&Client::new(), sized("200 OK", "utf-8", b"{\"ok\":true}")).await;
    assert_eq!(res.body.text().await.expect("utf-8"), "{\"ok\":true}");

    // No body, nothing to decode.
    let port = serve(vec![Step::Send(
        b"HTTP/1.1 204 No Content\r\nContent-Encoding: compress\r\n\r\n".to_vec(),
    )])
    .await;
    assert_eq!(
        Client::new().send(get(port)).await.expect("204").status,
        204
    );
}

#[tokio::test]
async fn an_error_status_with_an_unknown_coding_keeps_its_status_and_headers() {
    let body = br#"{"error":{"type":"rate_limit_error"}}"#;
    let mut response = format!(
        "HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\n\
         Content-Encoding: x-weird\r\nRetry-After: 7\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    response.extend_from_slice(body);
    let res = fetch(&Client::new(), response).await;
    assert_eq!(res.status, 429);
    assert_eq!(res.headers.get("retry-after").as_deref(), Some("7"));
    assert_eq!(
        res.headers.get("content-encoding").as_deref(),
        Some("x-weird")
    );
    assert_eq!(
        res.body.text().await.expect("raw body"),
        std::str::from_utf8(body).expect("utf-8")
    );
}

/// `stream` followed by 8 MiB of zero bytes.
fn then_zeros(mut stream: Vec<u8>) -> Vec<u8> {
    stream.resize(stream.len() + 8 * 1024 * 1024, 0);
    stream
}

/// A chunked response carrying `wire` that never reaches its end: the server
/// parks after the last byte until the returned sender is dropped.
async fn never_ending(encoding: &str, wire: &[u8]) -> (u16, oneshot::Sender<()>) {
    let (hold, gate) = oneshot::channel();
    let mut script = vec![Step::Send(
        format!(
            "HTTP/1.1 200 OK\r\nContent-Encoding: {encoding}\r\n\
             Transfer-Encoding: chunked\r\n\r\n"
        )
        .into_bytes(),
    )];
    script.extend(wire.chunks(16 * 1024).map(|piece| Step::Send(chunk(piece))));
    script.push(Step::Gate(gate));
    (serve(script).await, hold)
}

#[tokio::test]
async fn bytes_after_a_finished_coding_fail_the_read_at_once() {
    // One stream, then 8 MiB of zeros. Stacked under gzip, a few KiB of wire
    // become megabytes offered to an inner stream that already ended; the
    // read must fail on the first of them, not buffer them until the body
    // ends — and this body never ends, so waiting would hang.
    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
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
        ("deflate", then_zeros(zlib(b"hi")), "deflate: trailing data"),
        ("br", then_zeros(unhex(BR_HELLO)), "br: trailing data"),
        ("zstd", then_zeros(zstd(b"hi")), "zstd: corrupt"),
    ];
    let patience = Duration::from_secs(5);
    for (encoding, wire, needle) in &cases {
        // Buffered.
        let (port, _hold) = never_ending(encoding, wire).await;
        let res = Client::new().send(get(port)).await.expect(encoding);
        let text = tokio::time::timeout(patience, res.body.text())
            .await
            .unwrap_or_else(|_| panic!("{encoding}: buffered read waited for the end"));
        decoding_error(text, needle);

        // Streamed.
        let (port, _hold) = never_ending(encoding, wire).await;
        let mut res = Client::new().send(get(port)).await.expect(encoding);
        let read = tokio::time::timeout(patience, read_all(&mut res))
            .await
            .unwrap_or_else(|_| panic!("{encoding}: streamed read waited for the end"));
        decoding_error(read, needle);
    }
}

#[tokio::test]
async fn an_empty_encoded_body_is_empty() {
    for encoding in ["gzip", "deflate", "br", "zstd"] {
        let res = fetch(&Client::new(), sized("200 OK", encoding, b"")).await;
        assert_eq!(res.body.text().await.expect(encoding), "");
    }
}

#[tokio::test]
async fn a_decompression_bomb_is_refused_by_buffered_reads_and_bounded_when_streamed() {
    let overflow = "error body exceeds 1048576 bytes";
    let zeros = vec![0u8; 2 * 1024 * 1024];
    let bombs: Vec<(&str, Vec<u8>)> = vec![
        ("gzip", gzip(&zeros)),
        ("deflate", zlib(&zeros)),
        ("zstd", zstd(&zeros)),
        ("br", unhex(BR_ZEROS_64MIB)),
    ];
    for (encoding, body) in &bombs {
        assert!(body.len() < 16 * 1024, "{encoding}: {} bytes", body.len());
        let res = fetch(&Client::new(), sized("500 Oops", encoding, body)).await;
        let err = res.body.text().await.expect_err(encoding);
        assert!(
            matches!(&err, HttpError::InvalidResponse(m) if m == overflow),
            "{encoding}: {err:?}"
        );
    }

    // Streamed, every piece is bounded: 64 MiB is never held at once.
    let mut res = fetch(
        &Client::new(),
        sized("200 OK", "br", &unhex(BR_ZEROS_64MIB)),
    )
    .await;
    let mut total = 0usize;
    while let Some(piece) = res.body.next_chunk().await {
        let piece = piece.expect("br");
        assert!(
            piece.len() <= 64 * 1024,
            "{} bytes in one piece",
            piece.len()
        );
        assert!(piece.iter().all(|&b| b == 0));
        total += piece.len();
    }
    assert_eq!(total, 64 * 1024 * 1024);

    // Encoded bytes count too: a body that decodes to nothing is not read
    // without end.
    let empty_member = gzip(b"");
    let nothing = empty_member.repeat(1024 * 1024 / empty_member.len() + 1);
    // Chunked, so no `Content-Length` refuses it before a byte is read.
    let mut response =
        b"HTTP/1.1 500 Oops\r\nContent-Encoding: gzip\r\nTransfer-Encoding: chunked\r\n\r\n"
            .to_vec();
    for piece in nothing.chunks(16 * 1024) {
        response.extend(chunk(piece));
    }
    response.extend_from_slice(b"0\r\n\r\n");
    let res = fetch(&Client::new(), response).await;
    let err = res.body.text().await.expect_err("encoded cap");
    assert!(
        matches!(&err, HttpError::InvalidResponse(m) if m == overflow),
        "{err:?}"
    );
}
