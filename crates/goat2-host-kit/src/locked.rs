//! Taking a std mutex whose poisoning is a bug: the panic names the calling line.

use std::sync::{Mutex, MutexGuard};

pub trait Locked<T: ?Sized> {
    /// `lock().unwrap()`: panics at the calling line when a holder panicked.
    #[track_caller]
    fn locked(&self) -> MutexGuard<'_, T>;
}

impl<T: ?Sized> Locked<T> for Mutex<T> {
    #[track_caller]
    fn locked(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_poisoned_lock_panics_at_the_calling_line() {
        let mutex = std::sync::Arc::new(Mutex::new(1));
        let holder = mutex.clone();
        let _ = std::thread::spawn(move || {
            let _held = holder.locked();
            panic!("poison");
        })
        .join();
        static LINE: Mutex<Option<(String, u32)>> = Mutex::new(None);
        let taker = std::thread::Builder::new().name("taker".into());
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(|info| {
            if std::thread::current().name() == Some("taker")
                && let Some(at) = info.location()
            {
                *LINE.lock().unwrap() = Some((at.file().into(), at.line()));
            }
        }));
        let line = line!() + 1;
        let taken = taker.spawn(move || *mutex.locked()).unwrap().join();
        std::panic::set_hook(hook);
        let panic = taken.unwrap_err();
        let text = panic.downcast_ref::<String>().unwrap();
        assert!(text.contains("PoisonError"), "{text}");
        assert_eq!(*LINE.lock().unwrap(), Some((file!().into(), line)));
    }
}
