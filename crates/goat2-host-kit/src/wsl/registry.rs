//! Passive WSL discovery: what the per-user `Lxss` registry key lists.
//!
//! Reading the key starts nothing. `wsl.exe` can start the WSL service and wake a stopped virtual
//! machine, so everything that runs without the person asking reads this instead
//! ([`discover_wsl_distros_passive`]); the state of a distribution is therefore always unknown here.

use std::collections::HashSet;

use super::{WslDistro, WslVersion, validate_distro_name};

/// Distributions read from the registry at most.
pub const MAX_LXSS_ENTRIES: usize = 64;

/// One subkey of `Lxss`, as stored.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LxssRegistryEntry {
    /// The subkey's name: the distribution's GUID in braces.
    pub guid: String,
    pub distribution_name: Option<String>,
    pub version: Option<u32>,
}

/// The distributions the registry lists, in its order. An entry without a valid name is left out
/// (one broken entry never hides the others), as is a repeated name; an unknown version stays unknown.
#[must_use]
pub fn parse_lxss_registry_entries(
    default_guid: Option<&str>,
    entries: &[LxssRegistryEntry],
) -> Vec<WslDistro> {
    let mut seen = HashSet::new();
    entries
        .iter()
        .take(MAX_LXSS_ENTRIES)
        .filter_map(|entry| {
            let name = entry.distribution_name.as_deref()?;
            validate_distro_name(name).ok()?;
            if !seen.insert(name.to_ascii_lowercase()) {
                return None;
            }
            Some(WslDistro {
                name: name.to_owned(),
                state: None,
                version: match entry.version {
                    Some(1) => Some(WslVersion::V1),
                    Some(2) => Some(WslVersion::V2),
                    _ => None,
                },
                is_default: default_guid.is_some_and(|guid| guid.eq_ignore_ascii_case(&entry.guid)),
            })
        })
        .collect()
}

/// This user's WSL distributions without running `wsl.exe` or waking one. Empty when WSL was never
/// set up, and off Windows.
#[must_use]
pub fn discover_wsl_distros_passive() -> Vec<WslDistro> {
    #[cfg(windows)]
    {
        let (default_guid, entries) = win::read_lxss();
        parse_lxss_registry_entries(default_guid.as_deref(), &entries)
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

#[cfg(windows)]
mod win {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD, REG_SZ, RegCloseKey, RegEnumKeyExW,
        RegOpenKeyExW, RegQueryValueExW,
    };

    use super::{LxssRegistryEntry, MAX_LXSS_ENTRIES};

    const LXSS: &str = r"Software\Microsoft\Windows\CurrentVersion\Lxss";
    /// A registry key name is at most 255 characters.
    const KEY_NAME_MAX: usize = 256;
    /// Longest string value read, in UTF-16 units.
    const VALUE_MAX: usize = 1024;

    struct Key(HKEY);

    impl Key {
        fn open(parent: HKEY, path: &str) -> Option<Self> {
            let path = wide(path);
            let mut key: HKEY = std::ptr::null_mut();
            // SAFETY: `path` is NUL-terminated and `key` is a valid place for the handle.
            let got = unsafe { RegOpenKeyExW(parent, path.as_ptr(), 0, KEY_READ, &mut key) };
            (got == ERROR_SUCCESS).then_some(Self(key))
        }

        fn subkey(&self, index: u32) -> Option<String> {
            let mut name = [0u16; KEY_NAME_MAX];
            let mut len = name.len() as u32;
            // SAFETY: `name` is writable for `len` units; the optional outputs are null.
            let got = unsafe {
                RegEnumKeyExW(
                    self.0,
                    index,
                    name.as_mut_ptr(),
                    &mut len,
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            (got == ERROR_SUCCESS)
                .then(|| name.get(..len as usize).map(String::from_utf16_lossy))
                .flatten()
        }

        fn string(&self, name: &str) -> Option<String> {
            let name = wide(name);
            let mut value = [0u16; VALUE_MAX];
            let mut bytes = std::mem::size_of_val(&value) as u32;
            let mut kind = 0;
            // SAFETY: `value` is writable for `bytes` bytes and `name` is NUL-terminated.
            let got = unsafe {
                RegQueryValueExW(
                    self.0,
                    name.as_ptr(),
                    std::ptr::null(),
                    &mut kind,
                    value.as_mut_ptr().cast(),
                    &mut bytes,
                )
            };
            if got != ERROR_SUCCESS || kind != REG_SZ {
                return None;
            }
            let units = value.get(..bytes as usize / 2)?;
            let end = units
                .iter()
                .position(|unit| *unit == 0)
                .unwrap_or(units.len());
            String::from_utf16(&units[..end]).ok()
        }

        fn number(&self, name: &str) -> Option<u32> {
            let name = wide(name);
            let mut value = 0u32;
            let mut bytes = std::mem::size_of::<u32>() as u32;
            let mut kind = 0;
            // SAFETY: `value` is writable for `bytes` bytes and `name` is NUL-terminated.
            let got = unsafe {
                RegQueryValueExW(
                    self.0,
                    name.as_ptr(),
                    std::ptr::null(),
                    &mut kind,
                    (&raw mut value).cast(),
                    &mut bytes,
                )
            };
            (got == ERROR_SUCCESS && kind == REG_DWORD).then_some(value)
        }
    }

    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: the handle came from RegOpenKeyExW and is closed once.
            unsafe { RegCloseKey(self.0) };
        }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub(super) fn read_lxss() -> (Option<String>, Vec<LxssRegistryEntry>) {
        let Some(root) = Key::open(HKEY_CURRENT_USER, LXSS) else {
            return (None, Vec::new());
        };
        let entries = (0..MAX_LXSS_ENTRIES as u32)
            .map_while(|index| root.subkey(index))
            .filter_map(|guid| {
                let key = Key::open(root.0, &guid)?;
                Some(LxssRegistryEntry {
                    distribution_name: key.string("DistributionName"),
                    version: key.number("Version"),
                    guid,
                })
            })
            .collect();
        (root.string("DefaultDistribution"), entries)
    }
}
