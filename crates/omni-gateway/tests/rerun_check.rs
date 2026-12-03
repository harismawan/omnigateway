//! `common::check_child`, which every re-exec test and the layout guard
//! `re_exec_tests_require_the_child_ran` trust: a child passes only when it
//! exited 0 and reported exactly one passed test, never on success alone.

use crate::common::check_child;
use std::process::{ExitStatus, Output};

const ONE_PASSED: &str = "\nrunning 1 test\ntest probe ... ok\n\n\
    test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 9 filtered out; finished in 0.00s\n\n";
const NONE_RAN: &str = "\nrunning 0 tests\n\n\
    test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 10 filtered out; finished in 0.00s\n\n";
const ONE_FAILED: &str = "\nrunning 1 test\ntest probe ... FAILED\n\n\
    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 9 filtered out; finished in 0.00s\n\n";

fn exited(success: bool, stdout: &str) -> Output {
    let status = if success {
        ExitStatus::default()
    } else {
        failed()
    };
    Output {
        status,
        stdout: stdout.into(),
        stderr: b"child stderr".to_vec(),
    }
}

#[cfg(unix)]
fn failed() -> ExitStatus {
    std::os::unix::process::ExitStatusExt::from_raw(1 << 8)
}

#[cfg(windows)]
fn failed() -> ExitStatus {
    std::os::windows::process::ExitStatusExt::from_raw(101)
}

#[test]
fn a_child_that_passed_its_one_test_is_accepted() {
    assert_eq!(check_child(&exited(true, ONE_PASSED), "probe"), ONE_PASSED);
}

#[test]
#[should_panic(expected = "probe: child")]
fn a_child_that_ran_no_test_is_refused() {
    check_child(&exited(true, NONE_RAN), "probe");
}

#[test]
#[should_panic(expected = "probe: child")]
fn a_child_whose_test_failed_is_refused() {
    check_child(&exited(false, ONE_FAILED), "probe");
}

#[test]
#[should_panic(expected = "probe: child")]
fn a_child_that_exited_nonzero_is_refused_whatever_it_printed() {
    check_child(&exited(false, ONE_PASSED), "probe");
}

#[test]
#[should_panic(expected = "probe: child")]
fn a_child_that_passed_more_than_one_test_is_refused() {
    check_child(
        &exited(true, &ONE_PASSED.replace("ok. 1 passed", "ok. 11 passed")),
        "probe",
    );
}
