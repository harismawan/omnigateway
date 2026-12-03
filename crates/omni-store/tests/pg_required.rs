mod common;

#[test]
fn required_database_cannot_silently_skip() {
    if std::env::var_os("OMNI_PG_REQUIRED_CHILD").is_some() {
        common::pg::base_url("required database probe");
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().expect("exe"))
        .args([
            "--exact",
            "required_database_cannot_silently_skip",
            "--nocapture",
        ])
        .env("OMNI_PG_REQUIRED_CHILD", "1")
        .env("OMNI_TEST_REQUIRE_PG", "1")
        .env_remove("OMNI_TEST_DATABASE_URL")
        .output()
        .expect("probe");
    // The child must fail in this test, on the requirement: a name that
    // matches no test runs 0 tests and exits 0, and any other panic would
    // hide a skip.
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success()
            && stdout.contains("test result: FAILED. 0 passed; 1 failed;")
            && stderr.contains("OMNI_TEST_REQUIRE_PG=1 requires OMNI_TEST_DATABASE_URL"),
        "required PG silently skipped: child {}\n{stdout}{stderr}",
        output.status
    );
}
