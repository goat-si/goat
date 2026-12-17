//! A request belongs to its handle, so release can run on any executor thread.
use super::Level;
use std::io;

pub(super) trait Power {
    fn set(&self, level: Level) -> io::Result<()>;
    fn clear(&self, level: Level);
}

pub(super) struct Request<H: Power> {
    handle: H,
    level: Level,
}

impl<H: Power> Request<H> {
    fn new(handle: H, level: Level) -> io::Result<Self> {
        // Display alone does not prevent system sleep.
        handle.set(Level::Idle)?;
        let mut request = Self {
            handle,
            level: Level::Idle,
        };
        if level == Level::Display {
            request.handle.set(Level::Display)?;
            request.level = Level::Display;
        }
        Ok(request)
    }
}

impl<H: Power> Drop for Request<H> {
    fn drop(&mut self) {
        if self.level == Level::Display {
            self.handle.clear(Level::Display);
        }
        self.handle.clear(Level::Idle);
        // The owned handle closes after the matching clears, including on partial acquisition.
    }
}

#[cfg(windows)]
mod native {
    use super::*;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        System::{
            Power::{
                POWER_REQUEST_TYPE, PowerClearRequest, PowerCreateRequest,
                PowerRequestDisplayRequired, PowerRequestSystemRequired, PowerSetRequest,
            },
            SystemServices::POWER_REQUEST_CONTEXT_VERSION,
            Threading::{POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0},
        },
    };

    fn kind(level: Level) -> POWER_REQUEST_TYPE {
        match level {
            Level::Idle => PowerRequestSystemRequired,
            Level::Display => PowerRequestDisplayRequired,
        }
    }

    impl Power for OwnedHandle {
        fn set(&self, level: Level) -> io::Result<()> {
            // SAFETY: the borrowed handle is a live power request.
            if unsafe { PowerSetRequest(self.as_raw_handle(), kind(level)) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }

        fn clear(&self, level: Level) {
            // SAFETY: drop balances each successful set before closing the handle.
            if unsafe { PowerClearRequest(self.as_raw_handle(), kind(level)) } == 0 {
                tracing::debug!(?level, "keep-awake power request clear failed");
            }
        }
    }

    pub(in crate::keep_awake) fn acquire(level: Level) -> io::Result<Request<OwnedHandle>> {
        let mut reason: Vec<u16> = "Agents are working\0".encode_utf16().collect();
        let context = REASON_CONTEXT {
            Version: POWER_REQUEST_CONTEXT_VERSION,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 {
                SimpleReasonString: reason.as_mut_ptr(),
            },
        };
        // SAFETY: the selected union field holds a terminated string live through the call.
        let raw = unsafe { PowerCreateRequest(&context) };
        if raw == INVALID_HANDLE_VALUE || raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: success transfers a unique handle released by CloseHandle.
        Request::new(unsafe { OwnedHandle::from_raw_handle(raw) }, level)
    }
}

#[cfg(windows)]
pub(super) use native::acquire;

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Debug, PartialEq)]
    enum Event {
        Set(Level),
        Clear(Level),
        Close,
    }

    struct Handle<'a> {
        fail: Option<Level>,
        events: &'a RefCell<Vec<Event>>,
    }

    impl Power for Handle<'_> {
        fn set(&self, level: Level) -> io::Result<()> {
            self.events.borrow_mut().push(Event::Set(level));
            if self.fail == Some(level) {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            Ok(())
        }

        fn clear(&self, level: Level) {
            self.events.borrow_mut().push(Event::Clear(level));
        }
    }

    impl Drop for Handle<'_> {
        fn drop(&mut self) {
            self.events.borrow_mut().push(Event::Close);
        }
    }

    #[test]
    fn clears_only_successful_requests_before_close() {
        use Event::*;
        use Level::*;
        for (level, fail, expected) in [
            (Idle, None, vec![Set(Idle), Clear(Idle), Close]),
            (
                Display,
                None,
                vec![Set(Idle), Set(Display), Clear(Display), Clear(Idle), Close],
            ),
            (Display, Some(Idle), vec![Set(Idle), Close]),
            (
                Display,
                Some(Display),
                vec![Set(Idle), Set(Display), Clear(Idle), Close],
            ),
        ] {
            let events = RefCell::default();
            let request = Request::new(
                Handle {
                    fail,
                    events: &events,
                },
                level,
            );
            assert_eq!(request.is_err(), fail.is_some());
            drop(request);
            assert_eq!(events.into_inner(), expected);
        }
    }
}
