#[test]
fn array_coercion_small_stack() {
    const CHILD: &str = "OMNI_COERCION_DEPTH_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let out = std::process::Command::new(std::env::current_exe().expect("exe"))
            .args(["--exact", "array_coercion_small_stack", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .expect("child");
        // `--exact` on a name that matches no test runs 0 tests and exits 0:
        // the child must report that it passed this one.
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.contains("test result: ok. 1 passed;"),
            "coercion child: {}\n{stdout}{}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        return;
    }
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let mut value = serde_json::Value::from(42);
            for _ in 0..39_990 {
                value = serde_json::Value::Array(vec![value]);
            }
            assert_eq!(omni_ir::js::to_string(Some(&value)), "42");
            assert_eq!(omni_ir::js::to_number(Some(&value)), 42.0);
            omni_ir::deep::drop(value);
        })
        .expect("spawn")
        .join()
        .expect("join");
}
