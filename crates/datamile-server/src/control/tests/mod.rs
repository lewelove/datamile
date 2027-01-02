use super::{OpenSessionRequest, open_session};

/// A successful control session keeps the commit gate until its guard drops.
/// This catches a session open that does not hold the gate against a reload.
#[tokio::test]
async fn open_session_holds_the_commit_gate() {
    let state = crate::tests::empty_test_state();
    let request = OpenSessionRequest::new(env!("CARGO_PKG_VERSION"));
    let (_response, gate) = open_session(state.server(), request)
        .await
        .expect("the test session opens");

    let mut write = Box::pin(state.commit_write());
    let waker = std::task::Waker::noop();
    let mut context = std::task::Context::from_waker(waker);
    assert!(
        std::future::Future::poll(write.as_mut(), &mut context).is_pending(),
        "an open session must hold the commit gate"
    );

    drop(gate);
    let _write = write.await;
}
