//! Which direct links are watched closely when a frame comes in just after the person went to another thread.

use goat2_mobile_transport::liveness::WORK_HOLD;

use super::tests::test_handle;
use crate::native_client_ffi::NativeClientHandle;
use crate::thread_session_ffi::FfiClientSurface;

fn show(handle: &NativeClientHandle, environment_id: &str, thread_id: &str) {
    let surface = FfiClientSurface::Thread {
        environment_id: environment_id.into(),
        thread_id: thread_id.into(),
    };
    handle.set_active_surface(surface, 100).expect("surface");
}

fn turn_starts(handle: &NativeClientHandle, machine: &str, epoch: u64, thread_id: &str) {
    let frame = format!(
        r#"{{"type":"thread_status","threadId":"{thread_id}","isRunning":true,"title":"T"}}"#
    );
    handle
        .ingest_raw_frame(machine.into(), format!("sock-{machine}"), epoch, frame, 200)
        .expect("ingest");
}

fn attach(handle: &NativeClientHandle, machine: &str) -> u64 {
    let socket = format!("sock-{machine}");
    handle.megazord().pen.insert_test_direct_socket(&socket);
    let attached = handle.attach_socket(machine.into(), socket, 100);
    attached.expect("attach").attachment_epoch
}

async fn works(handle: &NativeClientHandle, machine: &str) -> bool {
    tokio::time::advance(WORK_HOLD).await;
    let socket = format!("sock-{machine}");
    handle.megazord().pen.test_socket_works(&socket)
}

fn late_frame(handle: &NativeClientHandle, machine: &str, thread_id: &str) {
    let socket = format!("sock-{machine}");
    let reported = handle
        .megazord()
        .report_running_frame(&socket, machine, thread_id);
    reported.expect("report");
}

#[tokio::test(start_paused = true)]
async fn a_late_frame_does_not_wake_the_link_of_the_machine_that_was_left() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = test_handle(&dir);
    let (one, two) = (attach(&handle, "one"), attach(&handle, "two"));
    turn_starts(&handle, "two", two, "b");
    show(&handle, "one", "a");
    turn_starts(&handle, "one", one, "a");
    assert!(works(&handle, "one").await);
    show(&handle, "two", "b");
    late_frame(&handle, "one", "a");
    assert!(!works(&handle, "one").await, "nobody looks at it");
    assert!(works(&handle, "two").await);
}

#[tokio::test(start_paused = true)]
async fn a_late_frame_leaves_the_turn_of_the_next_thread_on_the_same_link_alone() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = test_handle(&dir);
    let one = attach(&handle, "one");
    turn_starts(&handle, "one", one, "b");
    show(&handle, "one", "a");
    turn_starts(&handle, "one", one, "a");
    show(&handle, "one", "b");
    late_frame(&handle, "one", "a");
    assert!(works(&handle, "one").await, "b runs on the screen");
}
