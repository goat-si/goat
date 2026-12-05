//! Darwin event hints only; periodic sampling supplies the authoritative values.
use std::{
    io::{self, Read},
    os::fd::IntoRawFd,
    os::unix::net::UnixStream,
    sync::Arc,
};
use tokio::{
    io::{Interest, unix::AsyncFd},
    sync::{Notify, watch},
};

unsafe extern "C" {
    fn goat_pressure_start(writer: libc::c_int, coverage: *mut libc::c_int) -> *mut libc::c_void;
    fn goat_pressure_stop(handle: *mut libc::c_void);
}

struct Registration(*mut libc::c_void);
// The native handle is only stopped once, on drop; callbacks own separate native state.
unsafe impl Send for Registration {}
impl Drop for Registration {
    fn drop(&mut self) {
        // SAFETY: start returned this retained handle and it is released exactly once.
        unsafe { goat_pressure_stop(self.0) }
    }
}

fn register() -> io::Result<(
    Registration,
    AsyncFd<UnixStream>,
    crate::PressureEventCoverage,
)> {
    let (socket, writer) = goat2_engine_api::spawn_guard::unix_stream_pair()?;
    socket.set_nonblocking(true)?;
    writer.set_nonblocking(true)?;
    // SAFETY: ownership of the writer descriptor transfers to the native registration,
    // including on failure. The callback never accesses Rust state.
    let mut bits = 0;
    let handle = unsafe { goat_pressure_start(writer.into_raw_fd(), &mut bits) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    let registration = Registration(handle);
    // SAFETY: UnixStream owns a stable descriptor until the AsyncFd is dropped.
    let fd = unsafe { AsyncFd::register_with_interest(socket, Interest::READABLE) }?;
    Ok((
        registration,
        fd,
        crate::PressureEventCoverage {
            essential: bits & 1 != 0,
            power: bits & 2 != 0,
        },
    ))
}

/// Watch for OS hints until dropped. Failure leaves the periodic sampler in charge.
pub async fn watch(notify: Arc<Notify>, coverage: watch::Sender<crate::PressureEventCoverage>) {
    let Ok((_registration, fd, registered)) = register() else {
        tracing::debug!("macOS pressure event registration unavailable");
        return;
    };
    if !registered.essential || !registered.power {
        tracing::debug!(?registered, "macOS pressure event sources incomplete");
    }
    coverage.send_replace(registered);
    loop {
        let Ok(mut ready) = fd.readable().await else {
            break;
        };
        match ready.try_io(|inner| {
            let mut buf = [0; 1024];
            inner.get_ref().read(&mut buf)
        }) {
            Ok(Ok(0)) | Ok(Err(_)) => break,
            Ok(Ok(_)) => notify.notify_one(),
            Err(_) => continue,
        }
    }
    tracing::debug!("macOS pressure event reader stopped");
    coverage.send_replace(crate::PressureEventCoverage::default());
    notify.notify_one();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    // Post through Foundation's actual observer without exporting a test hook in the bridge.
    #[link(name = "objc")]
    unsafe extern "C" {
        fn objc_getClass(name: *const libc::c_char) -> *mut libc::c_void;
        fn sel_registerName(name: *const libc::c_char) -> *mut libc::c_void;
        fn objc_msgSend();
        static NSProcessInfoThermalStateDidChangeNotification: *mut libc::c_void;
    }

    fn post_thermal() {
        // SAFETY: selectors and signatures match NSNotificationCenter methods. The
        // notification name is Foundation's process-lifetime constant.
        unsafe {
            let class = objc_getClass(c"NSNotificationCenter".as_ptr());
            let default_center = sel_registerName(c"defaultCenter".as_ptr());
            let post = sel_registerName(c"postNotificationName:object:".as_ptr());
            let get: unsafe extern "C" fn(
                *mut libc::c_void,
                *mut libc::c_void,
            ) -> *mut libc::c_void = std::mem::transmute(objc_msgSend as *const ());
            let send: unsafe extern "C" fn(
                *mut libc::c_void,
                *mut libc::c_void,
                *mut libc::c_void,
                *mut libc::c_void,
            ) = std::mem::transmute(objc_msgSend as *const ());
            send(
                get(class, default_center),
                post,
                NSProcessInfoThermalStateDidChangeNotification,
                std::ptr::null_mut(),
            );
        }
    }

    async fn wake(fd: &AsyncFd<UnixStream>, expected: u8) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let mut ready = fd.readable().await.unwrap();
                if let Ok(result) = ready.try_io(|inner| {
                    let mut buf = [0; 1024];
                    let n = inner.get_ref().read(&mut buf)?;
                    Ok((n, buf.contains(&expected)))
                }) {
                    let (n, found) = result.unwrap();
                    assert!(n > 0);
                    if found {
                        break;
                    }
                }
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn native_initial_and_foundation_wakes_and_repeated_teardown() {
        for _ in 0..10 {
            let (first, fd, _) = register().unwrap();
            let (second, other, _) = register().unwrap();
            wake(&fd, b'I').await;
            wake(&other, b'I').await;
            post_thermal();
            wake(&fd, b'T').await;
            wake(&other, b'T').await;
            drop(fd);
            // The first observer synchronously writes after its reader closes. The
            // process must survive EPIPE, and the second observer must still work.
            post_thermal();
            wake(&other, b'T').await;
            drop(first);
            post_thermal();
            wake(&other, b'T').await;
            drop(other);
            drop(second);
            post_thermal();
        }
    }
}
