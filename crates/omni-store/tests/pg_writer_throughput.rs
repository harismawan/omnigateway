//! The Postgres writer's commit capacity on whatever server
//! `OMNI_TEST_DATABASE_URL` names. A measurement for the report, not a gate
//! on speed. Run with
//! `cargo test -p omni-store --test pg_writer_throughput -- --ignored --nocapture`
//! (and `--release` for a number that means anything about production).
//!
//! The load is the bench's shape (`writer_throughput.rs`): a Begin per
//! request, then its Finish a millisecond later, one key, one model, and
//! request ids either random (v4, the legacy mint) or time-ordered (v7, as
//! the gateway mints). Offered as fast as the producer can, with the gateway's
//! producer protocol: each request reserves its Finish slot before its Begin
//! (`try_reserve_finishes`), sends the Begin best-effort (a refusal is
//! counted, never retried), and files the Finish into that slot
//! (`WriterHandle::finish`).
//!
//! A Begin is optional: the writer refuses it once half or less of the queue
//! credit is free (`docs/deploying.md`, "The request-log writer under load").
//! Credits are held by reservations and queued events and returned only when
//! the writer dequeues, so how many Begins are shed depends on the queue size
//! as well as the writer's speed. The queue is sized (see `capacity`) so
//! that no Begin can be shed however slow the writer is: every run commits
//! exactly two events per request, the load the figures before the shedding
//! rule (c62ce332) were measured on.
//!
//! What a run asserts, after the writer closes: no Begin was shed, no
//! reservation failed, every Finish was queued, and nothing failed, was
//! refused or dropped (`failed`, `refused`, `dropped`, `optional_dropped`,
//! `terminal_dropped` all zero), so `written` is `2 × requests`. It prints
//! `events/s` (committed events per second of wall time), `req/s` (requests
//! per second, `events/s / 2`), and `begins shed=` so a change to the sizing
//! or the rule shows in the output, not only in a failed assertion.

mod common;

use common::pg::{TestDb, base_url};
use omni_store::pg::{PgConfig, PgStore};
use omni_store::writer::{FinishSlot, LogEvent, PendingLog, RequestLog, Writer, WriterConfig};
use std::time::Instant;

fn begin(id: &str, at: i64) -> LogEvent {
    LogEvent::Begin(PendingLog {
        id: id.into(),
        at,
        api_key_id: Some("key_0123456789abcdef".into()),
        requested_model: "bench-c1".into(),
        resolved_provider: Some("custom".into()),
        resolved_model: Some("mock-c1-d0".into()),
        credential_id: Some("cred_0123456789abcdef".into()),
    })
}

fn finish(id: &str, at: i64) -> RequestLog {
    let mut log = RequestLog::new(id, at, 200);
    log.api_key_id = Some("key_0123456789abcdef".into());
    log.requested_model = "bench-c1".into();
    log.resolved_provider = Some("custom".into());
    log.resolved_model = Some("mock-c1-d0".into());
    log.credential_id = Some("cred_0123456789abcdef".into());
    log.attempts = 1;
    log.input_tokens = 12;
    log.output_tokens = 5;
    log.ttft_ms = Some(1);
    log.duration_ms = 1;
    log.cost_usd = 0.000_022;
    log
}

fn mix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn id(n: u64, v7: bool) -> String {
    let (a, b) = (mix(n), mix(n ^ 0x5555_5555_5555_5555));
    if v7 {
        let ms = 1_794_007_800_000 + n / 50;
        format!(
            "req_{:08x}-{:04x}-7{:03x}-{:012x}",
            ms >> 16,
            ms & 0xffff,
            n & 0xfff,
            b
        )
    } else {
        format!("req_{:016x}{:016x}", a, b)
    }
}

/// The smallest queue at which no Begin of a `requests`-request run can be
/// shed, however slow the writer.
///
/// The Postgres writer holds `C` credits (`C` = the capacity). A reservation
/// takes one, a queued Begin takes one, a Finish spends its reservation's, and
/// a credit comes back only when the writer dequeues its event. So with
/// nothing dequeued, `2k - 1` are in use when request `k` sends its Begin
/// (`k` reservations, `k - 1` Begins). `try_credit` refuses an optional event
/// while free credits are `<= C / 2` (integer division), so that Begin is
/// accepted iff `C - (2k - 1) > C / 2`, i.e. `ceil(C / 2) >= 2k`. The last
/// request (`k = requests`) is the worst: `C >= 4 * requests - 1`. Dequeues
/// only free credits, so this holds at any writer speed. The old
/// `requests * 2 + 16` let roughly half the Begins be shed.
fn capacity(requests: u64) -> usize {
    usize::try_from(requests * 4 - 1).expect("capacity")
}

async fn run(base: &str, requests: u64, v7: bool, max_batch: usize) {
    let db = TestDb::create(base, &format!("tp_{v7}_{max_batch}")).await;
    let store = PgStore::open(PgConfig::new(&db.url), 0)
        .await
        .expect("open");
    let writer = Writer::spawn_postgres(
        store,
        WriterConfig {
            node_id: "bench".into(),
            capacity: capacity(requests),
            max_batch,
            ..WriterConfig::default()
        },
    )
    .expect("spawn");
    let h = writer.handle();
    let t0: i64 = 1_794_007_800_000;
    let started = Instant::now();
    let mut prev: Vec<(String, Option<FinishSlot>)> = Vec::new();
    let mut shed = 0u64;
    for chunk in 0..requests / 50 {
        let at = t0 + i64::try_from(chunk).expect("chunk");
        let mut ids = Vec::with_capacity(50);
        for n in chunk * 50..chunk * 50 + 50 {
            let i = id(n, v7);
            let [slot] = h
                .try_reserve_finishes::<1>()
                .unwrap_or_else(|e| panic!("the queue is sized to the run: {e:?}"))
                .into_slots();
            assert!(slot.is_some(), "a Postgres writer reserves a slot");
            // A refused Begin is load shedding: the gateway drops it too, so
            // it is counted, not retried. `capacity` makes it impossible here.
            if !h.send(begin(&i, at)) {
                shed += 1;
            }
            ids.push((i, slot));
        }
        for (i, slot) in prev {
            assert!(h.finish(slot, finish(&i, at - 1)));
        }
        prev = ids;
        if chunk % 20 == 0 {
            tokio::task::yield_now().await;
        }
    }
    for (i, slot) in prev {
        assert!(h.finish(slot, finish(&i, t0)));
    }
    let stats = writer.close().await.expect("close");
    let secs = started.elapsed().as_secs_f64();
    #[allow(clippy::cast_precision_loss)]
    let (per_s, req_s, shed_pct) = (
        stats.written as f64 / secs,
        requests as f64 / secs,
        shed as f64 * 100.0 / requests as f64,
    );
    println!(
        "pg writer ({} build): ids={} max_batch={max_batch} events={} batches={} \
         {:.0} events/s ({:.0} req/s) in {:.2}s, begins shed={shed} ({shed_pct:.1}%)",
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        },
        if v7 { "v7" } else { "v4" },
        stats.written,
        stats.batches,
        per_s,
        req_s,
        secs
    );
    // After the line, so a failing run still shows what it measured.
    assert_eq!(shed, 0, "a Begin was shed: the queue is below `capacity`");
    assert_eq!(
        (stats.failed, stats.terminal_dropped, stats.refused),
        (0, 0, 0)
    );
    // Every drop is a shed Begin, and everything else was committed.
    assert_eq!((stats.dropped, stats.optional_dropped), (shed, shed));
    assert_eq!(stats.written, requests * 2 - shed);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "a measurement; run explicitly"]
async fn postgres_writer_throughput() {
    let Some(base) = base_url("postgres_writer_throughput") else {
        return;
    };
    for (v7, max_batch) in [(false, 4096), (true, 4096), (true, 512)] {
        run(&base, 100_000, v7, max_batch).await;
    }
}
