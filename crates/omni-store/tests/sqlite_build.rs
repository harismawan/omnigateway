//! The bundled SQLite is compiled with the root `.cargo/config.toml`'s
//! `LIBSQLITE3_FLAGS`: FTS3/FTS4, FTS5 and R*Tree are left out (binary size),
//! `dbstat` stays (`omni db stats` and the console's database panel read it).
//! A build that lost the config, or replaced it with an environment
//! `LIBSQLITE3_FLAGS`, fails here.

use omni_store::SqliteStore;

#[test]
fn bundled_sqlite_keeps_dbstat_and_leaves_out_full_text_search_and_rtree() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = SqliteStore::open(dir.path().join("options.db"), 0).expect("open");
    let conn = store.connection();

    let mut statement = conn.prepare("PRAGMA compile_options").expect("prepare");
    let options: Vec<String> = statement
        .query_map([], |r| r.get(0))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows");
    assert!(
        options.iter().any(|o| o == "ENABLE_DBSTAT_VTAB"),
        "{options:?}"
    );
    for absent in [
        "ENABLE_FTS3",
        "ENABLE_FTS3_PARENTHESIS",
        "ENABLE_FTS4",
        "ENABLE_FTS5",
        "ENABLE_RTREE",
    ] {
        assert!(
            !options.iter().any(|o| o == absent),
            "{absent}: {options:?}"
        );
    }

    // The modules themselves, not only the option list. `dbstat` is the
    // control: the same statement shape succeeds for a module that is built.
    let pages: i64 = conn
        .query_row("SELECT count(*) FROM dbstat", [], |r| r.get(0))
        .expect("dbstat");
    assert!(pages > 0, "{pages}");
    conn.execute_batch("CREATE VIRTUAL TABLE temp.probe_dbstat USING dbstat(main)")
        .expect("dbstat module");
    for module in ["fts3", "fts4", "fts5", "rtree"] {
        let err = conn
            .execute_batch(&format!(
                "CREATE VIRTUAL TABLE temp.probe_{module} USING {module}(a, b, c)"
            ))
            .expect_err(module);
        assert!(
            err.to_string()
                .contains(&format!("no such module: {module}")),
            "{module}: {err}"
        );
    }
}
