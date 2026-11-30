//! In its own test binary: `tracing`'s callsite interest is process-global,
//! and a test on another thread can cache it as uninterested.

mod common;

use common::log_capture::LogCapture;
use omni_gateway_core::snapshot::SnapshotHolder;
use omni_store::SqliteStore;

#[test]
fn a_model_that_does_not_read_is_dropped_with_a_warn_naming_it() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("omni.db");
    let store = SqliteStore::open(&path, 0).expect("store");
    rusqlite::Connection::open(&path)
        .expect("open")
        .execute(
            "INSERT INTO virtual_models (id, targets) VALUES ('broken-model', '{not json')",
            [],
        )
        .expect("insert");
    let captured = LogCapture::new(tracing::Level::INFO);
    let holder = tracing::subscriber::with_default(captured.clone(), || {
        SnapshotHolder::build(
            &store,
            omni_crypto::field::derive_key("warn-test-key-0123456"),
            0.0,
        )
    })
    .expect("build survives the bad row");
    assert!(holder.load().routing.models.is_empty());
    let log = captured.text();
    assert!(log.contains("WARN"), "{log}");
    assert!(log.contains("model=broken-model"), "{log}");
}
