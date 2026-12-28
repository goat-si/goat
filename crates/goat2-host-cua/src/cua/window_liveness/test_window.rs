//! A real top-level window of the test process, on a thread that answers messages or does not.

use std::ffi::c_void;
use std::sync::mpsc;
use std::time::Duration;

#[link(name = "user32")]
unsafe extern "system" {
    fn CreateWindowExW(
        ex_style: u32,
        class: *const u16,
        name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: isize,
        menu: isize,
        instance: isize,
        param: *mut c_void,
    ) -> isize;
    fn DestroyWindow(hwnd: isize) -> i32;
    fn PeekMessageW(message: *mut c_void, hwnd: isize, first: u32, last: u32, remove: u32) -> i32;
}

/// When the window's thread takes its messages.
#[derive(Clone, Copy)]
pub(crate) enum Answers {
    Always,
    Never,
    After(Duration),
}

/// Never shown. Dropping it ends its thread, which destroys it.
pub(crate) struct TestWindow {
    pub(crate) id: u64,
    release: Option<mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl TestWindow {
    /// The window exists when this returns.
    pub(crate) fn open(answers: Answers) -> Self {
        let (release, released) = mpsc::channel::<()>();
        let (opened_tx, opened) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
            // SAFETY: a system class whose NUL-terminated name outlives the call, and no parent.
            let hwnd = unsafe {
                CreateWindowExW(
                    0,
                    class.as_ptr(),
                    std::ptr::null(),
                    0,
                    0,
                    0,
                    64,
                    64,
                    0,
                    0,
                    0,
                    std::ptr::null_mut(),
                )
            };
            opened_tx.send(hwnd).unwrap();
            let ended = |wait| released.recv_timeout(wait) != Err(mpsc::RecvTimeoutError::Timeout);
            let answering = match answers {
                Answers::Always => true,
                Answers::Never => {
                    let _ = released.recv();
                    false
                }
                Answers::After(busy) => !ended(busy),
            };
            while answering && !ended(Duration::from_millis(5)) {
                // Larger than a MSG and aligned like one.
                let mut message = [0u64; 8];
                // SAFETY: "message" is writable and big enough, and this thread owns the window.
                while unsafe { PeekMessageW(message.as_mut_ptr().cast(), 0, 0, 0, 1) } != 0 {}
            }
            // SAFETY: this thread created the window and destroys it once.
            unsafe { DestroyWindow(hwnd) };
        });
        let hwnd = opened.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_ne!(hwnd, 0, "the test window was not created");
        Self {
            id: hwnd as u64,
            release: Some(release),
            thread: Some(thread),
        }
    }
}

impl Drop for TestWindow {
    fn drop(&mut self) {
        drop(self.release.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
