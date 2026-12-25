//! `SIFT_SCALE_CORPUS`: a footprint run measures the corpus it named, or does not launch.

use super::*;

/// Set in the child process alone: whether its launch should be `opened` or `refused`.
const EXPECTED: &str = "SIFT_ABI_TEST_EXPECTED_LAUNCH";

#[test]
fn a_directory_holding_no_corpus_does_not_attach() {
    let empty = scratch();
    assert_eq!(
        attach_scale_corpus(&mut sift_app::App::new(), &empty),
        Err(())
    );
}

/// The launch itself, run only in the child process
/// [`a_named_scale_corpus_is_opened_or_the_launch_is_refused`] starts. In any other run it has
/// nothing to do: naming the corpus here would name it to every test in this process.
#[test]
fn launch_with_the_named_corpus() {
    let Ok(expected) = std::env::var(EXPECTED) else {
        return;
    };
    if expected == "opened" {
        let app = start(drop_it, ignored_root());
        assert_eq!(accounts(app).len(), 5, "the corpus's accounts are not open");
        assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
        return;
    }
    ephemeral();
    let mut app: *mut SiftApp = core::ptr::null_mut();
    let init = SiftInit {
        container_root: SiftStr::new(ignored_root()),
        schedule: drop_it,
        schedule_context: core::ptr::null_mut(),
        arm_timer: never_fires,
        oauth_clients: SiftStr::new(""),
        registered_schemes: SiftStr::new(""),
        core_dumps_disabled: 1,
    };
    assert_eq!(
        unsafe { sift_initialize(callbacks(), init, &raw mut app) },
        SiftStatus::Failed,
        "a launch that did not open the corpus it was given still started"
    );
    assert!(app.is_null(), "a refused initialization wrote a handle");
}

/// Q-12: a figure recorded without the named corpus open would be another state's under this
/// one's name, so [`sift_initialize`] refuses rather than starting without it.
#[test]
fn a_named_scale_corpus_is_opened_or_the_launch_is_refused() {
    let launch = |corpus: &std::path::Path, expected: &str| {
        let out = std::process::Command::new(std::env::current_exe().expect("this test binary"))
            .args([
                "--exact",
                "entry::tests::scale_corpus::launch_with_the_named_corpus",
            ])
            .env("SIFT_SCALE_CORPUS", corpus)
            .env(EXPECTED, expected)
            .output()
            .expect("run the launch in a process of its own");
        let said = String::from_utf8_lossy(&out.stdout);
        // The count as well as the status: a filter that matches nothing also succeeds.
        assert!(
            out.status.success() && said.contains("1 passed"),
            "expected the launch to be {expected}:\n{said}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };

    let empty = scratch();
    launch(&empty, "refused");

    let written = scratch();
    let measured = sift_corpus::Scratch::measured();
    let small = sift_corpus::Scratch {
        options: sift_corpus::Options {
            shape: sift_corpus::Shape::SCALE.divided(1000).expect("divide"),
            ..measured.options
        },
        ..measured
    };
    sift_corpus::into_app(&mut sift_app::App::new(), &written, &small, &mut |_| {})
        .expect("write the corpus");
    launch(&written, "opened");
}
