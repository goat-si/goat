//! Darwin event hints only; periodic sampling supplies the authoritative values.
use std::{
    io::{self, Read},
    os::fd::IntoRawFd,
    os::unix::net::UnixStream,
    sync::Arc,
};
use tokio::{io::unix::AsyncFd, sync::Notify};

unsafe extern "C" {
    fn goat_pressure_start(writer: libc::c_int) -> *mut libc::c_void;
    fn goat_pressure_stop(handle: *mut libc::c_void);
    #[cfg(test)]
    fn goat_pressure_test_thermal();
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

fn register() -> io::Result<(Registration, AsyncFd<UnixStream>)> {
    // UnixStream creates close-on-exec sockets; serialize creation with child spawns
    // on platforms where the close-on-exec setup needs more than one syscall.
    let (socket, writer) = goat2_engine_api::spawn_guard::create_locked(UnixStream::pair)?;
    socket.set_nonblocking(true)?;
    writer.set_nonblocking(true)?;
    // SAFETY: ownership of the writer descriptor transfers to the native registration,
    // including on failure. The callback never accesses Rust state.
    let handle = unsafe { goat_pressure_start(writer.into_raw_fd()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    let registration = Registration(handle);
    Ok((registration, AsyncFd::new(socket)?))
}

/// Watch for OS hints until dropped. Failure leaves the periodic sampler in charge.
pub async fn watch(notify: Arc<Notify>) {
    let Ok((_registration, fd)) = register() else {
        tracing::debug!("macOS pressure event registration unavailable");
        return;
    };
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    async fn wake(fd: &AsyncFd<UnixStream>) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let mut ready = fd.readable().await.unwrap();
                if let Ok(result) = ready.try_io(|inner| {
                    let mut buf = [0; 1024];
                    inner.get_ref().read(&mut buf)
                }) {
                    assert!(result.unwrap() > 0);
                    break;
                }
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn native_initial_and_foundation_wakes_and_repeated_teardown() {
        for _ in 0..10 {
            let (first, fd) = register().unwrap();
            let (second, other) = register().unwrap();
            wake(&fd).await;
            wake(&other).await;
            // SAFETY: this posts a normal Foundation notification to the real observer.
            unsafe { goat_pressure_test_thermal() };
            wake(&fd).await;
            wake(&other).await;
            drop(fd);
            drop(first);
            // Exercise a surviving watcher and callbacks after the first reader closed.
            unsafe { goat_pressure_test_thermal() };
            wake(&other).await;
            drop(other);
            drop(second);
            unsafe { goat_pressure_test_thermal() };
        }
    }
}
