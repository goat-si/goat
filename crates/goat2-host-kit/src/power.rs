//! Whether the system is currently running on its internal battery.

#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Copy, PartialEq, Eq)]
enum Battery {
    Charging,
    Discharging,
    Full,
    Unknown,
}

#[cfg(any(target_os = "linux", test))]
fn interpret(batteries: &[Battery], adapters: &[bool]) -> Option<bool> {
    if batteries.is_empty() {
        return None;
    }
    let charging = batteries.contains(&Battery::Charging);
    let discharging = batteries.contains(&Battery::Discharging);
    let online = adapters.contains(&true);
    if (charging && discharging)
        || (online && discharging)
        || (charging && !adapters.is_empty() && !online)
    {
        return None;
    }
    if online || charging {
        Some(false)
    } else if discharging {
        Some(true)
    } else {
        None
    }
}

/// Returns `Some(true)` on battery, `Some(false)` on external power, or `None`
/// when reliable power-source information is unavailable. UPS power is unknown.
pub fn on_battery() -> Option<bool> {
    #[cfg(target_os = "linux")]
    {
        linux::read(std::path::Path::new("/sys/class/power_supply"))
    }
    #[cfg(target_os = "macos")]
    {
        macos::read()
    }
    #[cfg(target_os = "windows")]
    {
        windows::read()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        None
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{Battery, interpret};
    use std::{fs, path::Path};

    fn field(path: &Path, name: &str) -> Option<String> {
        fs::read_to_string(path.join(name))
            .ok()
            .map(|s| s.trim().to_owned())
    }

    pub(super) fn read(root: &Path) -> Option<bool> {
        let mut batteries = Vec::new();
        let mut adapters = Vec::new();
        for entry in fs::read_dir(root).ok()? {
            let path = entry.ok()?.path();
            if let Some(scope) = field(&path, "scope") {
                if scope != "System" {
                    continue;
                }
            }
            match field(&path, "type").as_deref() {
                Some("Battery") => {
                    if field(&path, "present").as_deref() == Some("0") {
                        continue;
                    }
                    batteries.push(match field(&path, "status").as_deref() {
                        Some("Charging") => Battery::Charging,
                        Some("Discharging") => Battery::Discharging,
                        Some("Full") | Some("Not charging") => Battery::Full,
                        _ => Battery::Unknown,
                    });
                }
                Some("Mains" | "USB" | "USB_C" | "USB_PD" | "USB_PD_DRP" | "Wireless") => {
                    match field(&path, "online").as_deref() {
                        Some("0") => adapters.push(false),
                        Some("1" | "2") => adapters.push(true),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        interpret(&batteries, &adapters)
    }
}

#[cfg(any(target_os = "windows", test))]
fn windows_status(ac: u8, flags: u8) -> Option<bool> {
    if flags == 255 || flags & 128 != 0 || (ac == 0 && flags & 8 != 0) {
        return None;
    }
    match ac {
        0 => Some(true),
        1 => Some(false),
        _ => None,
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

    pub(super) fn read() -> Option<bool> {
        let mut status = std::mem::MaybeUninit::<SYSTEM_POWER_STATUS>::uninit();
        // The API initializes the structure on success.
        if unsafe { GetSystemPowerStatus(status.as_mut_ptr()) } == 0 {
            return None;
        }
        let status = unsafe { status.assume_init() };
        super::windows_status(status.ACLineStatus, status.BatteryFlag)
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::{c_char, c_void};
    type CF = *const c_void;
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(value: CF);
        fn CFStringCreateWithCString(alloc: CF, text: *const c_char, encoding: u32) -> CF;
        fn CFEqual(a: CF, b: CF) -> u8;
    }
    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPSCopyPowerSourcesInfo() -> CF;
        fn IOPSGetProvidingPowerSourceType(info: CF) -> CF;
    }
    struct Owned(CF);
    impl Drop for Owned {
        fn drop(&mut self) {
            unsafe { CFRelease(self.0) }
        }
    }
    fn string(text: &'static [u8]) -> Option<Owned> {
        let value = unsafe {
            CFStringCreateWithCString(std::ptr::null(), text.as_ptr().cast(), 0x08000100)
        };
        if value.is_null() {
            None
        } else {
            Some(Owned(value))
        }
    }
    pub(super) fn read() -> Option<bool> {
        unsafe {
            let info = IOPSCopyPowerSourcesInfo();
            if info.is_null() {
                return None;
            }
            let info = Owned(info);
            let providing = IOPSGetProvidingPowerSourceType(info.0);
            if providing.is_null() {
                return None;
            }
            let battery = string(b"Battery Power\0")?;
            let ac = string(b"AC Power\0")?;
            if CFEqual(providing, battery.0) != 0 {
                Some(true)
            } else if CFEqual(providing, ac.0) != 0 {
                Some(false)
            } else {
                None
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_system_sources() {
        assert_eq!(interpret(&[], &[]), None);
        assert_eq!(interpret(&[Battery::Discharging], &[false]), Some(true));
        assert_eq!(interpret(&[Battery::Charging], &[true]), Some(false));
        assert_eq!(interpret(&[Battery::Full], &[true]), Some(false));
        assert_eq!(interpret(&[Battery::Full], &[]), None);
        assert_eq!(interpret(&[Battery::Discharging], &[true]), None);
        assert_eq!(interpret(&[Battery::Charging], &[false]), None);
        assert_eq!(
            interpret(&[Battery::Charging, Battery::Discharging], &[]),
            None
        );
        assert_eq!(interpret(&[Battery::Unknown], &[true]), Some(false));
        assert_eq!(interpret(&[Battery::Unknown], &[false]), None);
    }

    #[test]
    fn power_windows_status() {
        assert_eq!(windows_status(0, 1), Some(true));
        assert_eq!(windows_status(1, 8), Some(false));
        assert_eq!(windows_status(0, 8), None);
        assert_eq!(windows_status(1, 128), None);
        assert_eq!(windows_status(1, 255), None);
        assert_eq!(windows_status(255, 1), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn power_linux_scopes_and_adapters() {
        let root = tempfile::tempdir().unwrap();
        let device = root.path().join("mouse");
        std::fs::create_dir(&device).unwrap();
        std::fs::write(device.join("type"), "Battery\n").unwrap();
        std::fs::write(device.join("scope"), "Device\n").unwrap();
        std::fs::write(device.join("status"), "Discharging\n").unwrap();
        assert_eq!(linux::read(root.path()), None);
        let battery = root.path().join("BAT0");
        std::fs::create_dir(&battery).unwrap();
        std::fs::write(battery.join("type"), "Battery\n").unwrap();
        std::fs::write(battery.join("status"), "Discharging\n").unwrap();
        assert_eq!(linux::read(root.path()), Some(true));
        let adapter = root.path().join("AC");
        std::fs::create_dir(&adapter).unwrap();
        std::fs::write(adapter.join("type"), "Mains\n").unwrap();
        std::fs::write(adapter.join("online"), "1\n").unwrap();
        assert_eq!(linux::read(root.path()), None);
        std::fs::write(battery.join("status"), "Charging\n").unwrap();
        std::fs::write(adapter.join("online"), "2\n").unwrap();
        assert_eq!(linux::read(root.path()), Some(false));
        std::fs::write(battery.join("present"), "0\n").unwrap();
        assert_eq!(linux::read(root.path()), None);
    }
}
