//! Whether the system is currently running on its internal battery and its charge level.

/// Snapshot of system power source and internal battery charge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PowerState {
    /// `Some(true)` on battery, `Some(false)` on external power, `None` when unavailable.
    pub on_battery: Option<bool>,
    /// Aggregate internal battery charge percentage (`0..=100`), or `None` when unavailable.
    pub battery_percent: Option<u8>,
}

impl PowerState {
    /// Safety threshold below which keep-awake assertions are released/declined while on battery.
    pub const LOW_BATTERY_THRESHOLD_PERCENT: u8 = 20;

    /// Returns `true` when running on battery power and charge is strictly below 20%.
    pub fn is_low_battery(&self) -> bool {
        self.on_battery == Some(true)
            && self
                .battery_percent
                .is_some_and(|pct| pct < Self::LOW_BATTERY_THRESHOLD_PERCENT)
    }
}

/// Injectable power-state source for deterministic testing of battery safety guards.
pub trait PowerStateProvider: Send + Sync {
    fn power_state(&self) -> PowerState;
}

/// Live OS power-state provider backed by [`power_state`].
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemPowerStateProvider;

impl PowerStateProvider for SystemPowerStateProvider {
    fn power_state(&self) -> PowerState {
        power_state()
    }
}

#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Copy, PartialEq, Eq)]
enum Battery {
    Charging,
    Discharging,
    Full,
    Unknown,
}

#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Copy, PartialEq, Eq)]
struct BatterySample {
    status: Battery,
    capacity: Option<u8>,
    energy_now: Option<u64>,
    energy_full: Option<u64>,
}

#[cfg(any(target_os = "linux", test))]
fn aggregate_battery_percent(samples: &[BatterySample]) -> Option<u8> {
    let mut energy_now_sum: u128 = 0;
    let mut energy_full_sum: u128 = 0;
    let mut all_have_energy = !samples.is_empty();
    for sample in samples {
        match (sample.energy_now, sample.energy_full) {
            (Some(now), Some(full)) if full > 0 => {
                energy_now_sum = energy_now_sum.saturating_add(u128::from(now));
                energy_full_sum = energy_full_sum.saturating_add(u128::from(full));
            }
            _ => {
                all_have_energy = false;
            }
        }
    }
    if all_have_energy && energy_full_sum > 0 {
        let pct = energy_now_sum.saturating_mul(100) / energy_full_sum;
        return Some(pct.min(100) as u8);
    }
    let mut cap_sum: u64 = 0;
    let mut cap_count: u64 = 0;
    for sample in samples {
        if let Some(cap) = sample.capacity {
            cap_sum = cap_sum.saturating_add(u64::from(cap.min(100)));
            cap_count += 1;
        }
    }
    (cap_count > 0).then(|| (cap_sum / cap_count).min(100) as u8)
}

#[cfg(any(target_os = "linux", test))]
fn interpret(batteries: &[Battery], adapters: &[bool]) -> Option<bool> {
    if batteries.is_empty() {
        return None;
    }
    let charging = batteries.contains(&Battery::Charging);
    let discharging = batteries.contains(&Battery::Discharging);
    let online = adapters.contains(&true);
    if discharging && (charging || online) {
        return None;
    }
    if charging && !adapters.is_empty() && !online {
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

/// Returns the current system power source and internal battery charge level.
pub fn power_state() -> PowerState {
    #[cfg(target_os = "linux")]
    {
        linux::read_state(std::path::Path::new("/sys/class/power_supply"))
    }
    #[cfg(target_os = "macos")]
    {
        macos::read_state()
    }
    #[cfg(target_os = "windows")]
    {
        windows::read_state()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        PowerState::default()
    }
}

/// Returns `Some(true)` on battery, `Some(false)` on external power, or `None`
/// when reliable power-source information is unavailable. UPS power is unknown.
pub fn on_battery() -> Option<bool> {
    power_state().on_battery
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{Battery, BatterySample, PowerState, aggregate_battery_percent, interpret};
    use std::{fs, path::Path};

    fn field(path: &Path, name: &str) -> Option<String> {
        fs::read_to_string(path.join(name))
            .ok()
            .map(|s| s.trim().to_owned())
    }

    fn parse_u64(path: &Path, name: &str) -> Option<u64> {
        field(path, name)?.parse::<u64>().ok()
    }

    fn parse_percent(path: &Path, name: &str) -> Option<u8> {
        let value = field(path, name)?.parse::<u8>().ok()?;
        (value <= 100).then_some(value)
    }

    pub(super) fn read_state(root: &Path) -> PowerState {
        let Ok(entries) = fs::read_dir(root) else {
            return PowerState::default();
        };
        let mut batteries = Vec::new();
        let mut samples = Vec::new();
        let mut adapters = Vec::new();
        for entry in entries {
            let Ok(entry) = entry else {
                continue;
            };
            let path = entry.path();
            if let Some(scope) = field(&path, "scope")
                && scope != "System"
            {
                continue;
            }
            match field(&path, "type").as_deref() {
                Some("Battery") => {
                    if field(&path, "present").as_deref() == Some("0") {
                        continue;
                    }
                    let status = match field(&path, "status").as_deref() {
                        Some("Charging") => Battery::Charging,
                        Some("Discharging") => Battery::Discharging,
                        Some("Full") | Some("Not charging") => Battery::Full,
                        _ => Battery::Unknown,
                    };
                    let capacity = parse_percent(&path, "capacity");
                    let (energy_now, energy_full) = match (
                        parse_u64(&path, "energy_now"),
                        parse_u64(&path, "energy_full"),
                    ) {
                        (Some(now), Some(full)) => (Some(now), Some(full)),
                        _ => (
                            parse_u64(&path, "charge_now"),
                            parse_u64(&path, "charge_full"),
                        ),
                    };
                    batteries.push(status);
                    samples.push(BatterySample {
                        status,
                        capacity,
                        energy_now,
                        energy_full,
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
        PowerState {
            on_battery: interpret(&batteries, &adapters),
            battery_percent: aggregate_battery_percent(&samples),
        }
    }

    #[cfg(test)]
    pub(super) fn read(root: &Path) -> Option<bool> {
        read_state(root).on_battery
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

#[cfg(any(target_os = "windows", test))]
fn windows_power_state(ac: u8, flags: u8, life_percent: u8) -> PowerState {
    let on_battery = windows_status(ac, flags);
    let battery_percent = if flags == 255 || flags & 128 != 0 || life_percent > 100 {
        None
    } else {
        Some(life_percent)
    };
    PowerState {
        on_battery,
        battery_percent,
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use super::PowerState;
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

    pub(super) fn read_state() -> PowerState {
        let mut status = std::mem::MaybeUninit::<SYSTEM_POWER_STATUS>::uninit();
        // The API initializes the structure on success.
        if unsafe { GetSystemPowerStatus(status.as_mut_ptr()) } == 0 {
            return PowerState::default();
        }
        let status = unsafe { status.assume_init() };
        super::windows_power_state(
            status.ACLineStatus,
            status.BatteryFlag,
            status.BatteryLifePercent,
        )
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::PowerState;
    use std::ffi::{c_char, c_void};
    type CF = *const c_void;
    const CF_NUMBER_SINT64_TYPE: isize = 4;
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(value: CF);
        fn CFStringCreateWithCString(alloc: CF, text: *const c_char, encoding: u32) -> CF;
        fn CFEqual(a: CF, b: CF) -> u8;
        fn CFArrayGetCount(array: CF) -> isize;
        fn CFArrayGetValueAtIndex(array: CF, idx: isize) -> CF;
        fn CFDictionaryGetValue(dict: CF, key: CF) -> CF;
        fn CFGetTypeID(value: CF) -> usize;
        fn CFNumberGetTypeID() -> usize;
        fn CFNumberGetValue(number: CF, number_type: isize, value_ptr: *mut c_void) -> u8;
    }
    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPSCopyPowerSourcesInfo() -> CF;
        fn IOPSGetProvidingPowerSourceType(info: CF) -> CF;
        fn IOPSCopyPowerSourcesList(info: CF) -> CF;
        fn IOPSGetPowerSourceDescription(info: CF, ps: CF) -> CF;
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
    fn dict_i64(dict: CF, key: &Owned) -> Option<i64> {
        let raw = unsafe { CFDictionaryGetValue(dict, key.0) };
        if raw.is_null() || unsafe { CFGetTypeID(raw) != CFNumberGetTypeID() } {
            return None;
        }
        let mut out: i64 = 0;
        let ok = unsafe {
            CFNumberGetValue(
                raw,
                CF_NUMBER_SINT64_TYPE,
                (&mut out as *mut i64).cast::<c_void>(),
            )
        };
        (ok != 0).then_some(out)
    }
    fn read_battery_percent(info: CF) -> Option<u8> {
        let list_raw = unsafe { IOPSCopyPowerSourcesList(info) };
        if list_raw.is_null() {
            return None;
        }
        let list = Owned(list_raw);
        let type_key = string(b"Type\0")?;
        let internal_battery = string(b"InternalBattery\0")?;
        let current_key = string(b"Current Capacity\0")?;
        let max_key = string(b"Max Capacity\0")?;
        let count = unsafe { CFArrayGetCount(list.0) };
        let mut current_sum: u128 = 0;
        let mut max_sum: u128 = 0;
        for idx in 0..count {
            let ps = unsafe { CFArrayGetValueAtIndex(list.0, idx) };
            if ps.is_null() {
                continue;
            }
            // Borrowed per CoreFoundation Get Rule: must NOT be CFRelease'd.
            let desc = unsafe { IOPSGetPowerSourceDescription(info, ps) };
            if desc.is_null() {
                continue;
            }
            let ps_type = unsafe { CFDictionaryGetValue(desc, type_key.0) };
            if ps_type.is_null() || unsafe { CFEqual(ps_type, internal_battery.0) } == 0 {
                continue;
            }
            if let (Some(cur), Some(max)) = (dict_i64(desc, &current_key), dict_i64(desc, &max_key))
                && cur >= 0
                && max > 0
            {
                current_sum = current_sum.saturating_add(cur as u128);
                max_sum = max_sum.saturating_add(max as u128);
            }
        }
        if max_sum == 0 {
            return None;
        }
        Some((current_sum.saturating_mul(100) / max_sum).min(100) as u8)
    }
    pub(super) fn read_state() -> PowerState {
        unsafe {
            let info = IOPSCopyPowerSourcesInfo();
            if info.is_null() {
                return PowerState::default();
            }
            let info = Owned(info);
            let providing = IOPSGetProvidingPowerSourceType(info.0);
            let on_battery = if providing.is_null() {
                None
            } else if let (Some(battery), Some(ac)) =
                (string(b"Battery Power\0"), string(b"AC Power\0"))
            {
                if CFEqual(providing, battery.0) != 0 {
                    Some(true)
                } else if CFEqual(providing, ac.0) != 0 {
                    Some(false)
                } else {
                    None
                }
            } else {
                None
            };
            let battery_percent = read_battery_percent(info.0);
            PowerState {
                on_battery,
                battery_percent,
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
        assert_eq!(
            windows_power_state(0, 1, 19),
            PowerState {
                on_battery: Some(true),
                battery_percent: Some(19),
            }
        );
        assert_eq!(
            windows_power_state(0, 1, 255),
            PowerState {
                on_battery: Some(true),
                battery_percent: None,
            }
        );
        assert_eq!(
            windows_power_state(1, 128, 100),
            PowerState {
                on_battery: None,
                battery_percent: None,
            }
        );
    }

    #[test]
    fn power_state_low_battery_threshold() {
        assert!(
            PowerState {
                on_battery: Some(true),
                battery_percent: Some(19),
            }
            .is_low_battery()
        );
        assert!(
            !PowerState {
                on_battery: Some(true),
                battery_percent: Some(20),
            }
            .is_low_battery()
        );
        assert!(
            !PowerState {
                on_battery: Some(false),
                battery_percent: Some(10),
            }
            .is_low_battery()
        );
        assert!(
            !PowerState {
                on_battery: Some(true),
                battery_percent: None,
            }
            .is_low_battery()
        );
        assert!(
            !PowerState {
                on_battery: None,
                battery_percent: Some(5),
            }
            .is_low_battery()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn power_linux_capacity_and_energy_weighting() {
        let root = tempfile::tempdir().unwrap();
        let bat0 = root.path().join("BAT0");
        std::fs::create_dir(&bat0).unwrap();
        std::fs::write(bat0.join("type"), "Battery\n").unwrap();
        std::fs::write(bat0.join("status"), "Discharging\n").unwrap();
        std::fs::write(bat0.join("capacity"), "18\n").unwrap();
        let state = linux::read_state(root.path());
        assert_eq!(
            state,
            PowerState {
                on_battery: Some(true),
                battery_percent: Some(18),
            }
        );
        assert!(state.is_low_battery());

        // Energy-weighted aggregate across two batteries: (10 + 90) / (100 + 300) = 25%.
        std::fs::write(bat0.join("energy_now"), "10\n").unwrap();
        std::fs::write(bat0.join("energy_full"), "100\n").unwrap();
        let bat1 = root.path().join("BAT1");
        std::fs::create_dir(&bat1).unwrap();
        std::fs::write(bat1.join("type"), "Battery\n").unwrap();
        std::fs::write(bat1.join("status"), "Discharging\n").unwrap();
        std::fs::write(bat1.join("capacity"), "30\n").unwrap();
        std::fs::write(bat1.join("energy_now"), "90\n").unwrap();
        std::fs::write(bat1.join("energy_full"), "300\n").unwrap();
        let weighted = linux::read_state(root.path());
        assert_eq!(
            weighted,
            PowerState {
                on_battery: Some(true),
                battery_percent: Some(25),
            }
        );
        assert!(!weighted.is_low_battery());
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
