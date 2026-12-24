//! The PATH Windows gives a program started now, for a host that started earlier.
//!
//! An installer (Node.js, Volta, a vendor's CLI) writes the machine's or the account's PATH in the registry.
//! Explorer gives it to programs it starts from then on, and a running process keeps the PATH it has: "Install
//! Node.js, then Install again" could not work until GOAT was restarted. [refresh] adds what the registry gained
//! after the host's own entries, so it never reorders them.

/// entry with its %NAME% parts replaced by lookup's values. A name lookup does not know stays as written, and
/// [added] then leaves the entry out.
fn expand(entry: &str, lookup: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = entry;
    while let Some((before, after)) = rest.split_once('%') {
        out.push_str(before);
        match after.split_once('%') {
            Some((name, tail)) if !name.is_empty() => {
                match lookup(name) {
                    Some(value) => out.push_str(&value),
                    None => out.push_str(&format!("%{name}%")),
                }
                rest = tail;
            }
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The absolute folders of the registry's PATH values that current lacks, in order. Pure, so it is tested on
/// every OS.
pub fn added(
    current: &str,
    registry: &[String],
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Vec<String> {
    let key = |entry: &str| {
        entry
            .trim()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    };
    let mut present: Vec<String> = crate::path_env::split_windows(current)
        .iter()
        .map(|entry| key(entry))
        .collect();
    let mut out = Vec::new();
    for entry in registry
        .iter()
        .flat_map(|v| crate::path_env::split_windows(v))
    {
        let entry = expand(entry.trim(), lookup);
        if entry.contains('%') || !crate::path_env::windows_absolute(&entry) {
            continue;
        }
        if !present.contains(&key(&entry)) {
            present.push(key(&entry));
            out.push(entry);
        }
    }
    out
}

/// The folders the registry's PATH has and this process's lacks.
#[cfg(windows)]
pub fn missing_here() -> Vec<String> {
    let lookup = |name: &str| std::env::var(name).ok().or_else(|| registry_value(name));
    let values: Vec<String> = [Hive::Machine, Hive::User]
        .into_iter()
        .filter_map(|hive| read(hive, "Path"))
        .collect();
    added(&std::env::var("PATH").unwrap_or_default(), &values, &lookup)
}

/// Add the registry's new PATH folders to this process's PATH.
#[cfg(windows)]
pub fn refresh() {
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|p| p.into_inner());
    let missing = missing_here();
    if missing.is_empty() {
        return;
    }
    let mut path = std::env::var_os("PATH").unwrap_or_default();
    for dir in &missing {
        if !path.is_empty() {
            path.push(";");
        }
        path.push(dir);
    }
    crate::cli_dirs::note_added_folders(missing.into_iter().map(Into::into));
    // SAFETY: on Windows changing the environment is safe while other threads run (std::env::set_var).
    unsafe { std::env::set_var("PATH", path) };
}

#[cfg(windows)]
#[derive(Clone, Copy)]
enum Hive {
    Machine,
    User,
}

/// A variable the registry sets for programs started from now on, the account's before the machine's.
#[cfg(windows)]
fn registry_value(name: &str) -> Option<String> {
    read(Hive::User, name).or_else(|| read(Hive::Machine, name))
}

/// One environment value as the registry stores it (its %NAME% parts are not expanded).
#[cfg(windows)]
fn read(hive: Hive, name: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
        RegGetValueW,
    };
    let (root, key) = match hive {
        Hive::User => (HKEY_CURRENT_USER, "Environment"),
        Hive::Machine => (
            HKEY_LOCAL_MACHINE,
            "SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment",
        ),
    };
    let wide = |text: &str| text.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (key, name) = (wide(key), wide(name));
    let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND;
    // An environment value holds at most 32,767 characters.
    let mut buffer = vec![0u16; 32 * 1024];
    let mut bytes = (buffer.len() * 2) as u32;
    // SAFETY: both strings end with NUL, and buffer holds the bytes it is said to.
    let status = unsafe {
        RegGetValueW(
            root,
            key.as_ptr(),
            name.as_ptr(),
            flags,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    let end = buffer.iter().position(|&unit| unit == 0)?;
    (status == 0 && end > 0).then(|| String::from_utf16_lossy(&buffer[..end]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_new_absolute_folders_are_added_in_order() {
        let lookup = |name: &str| match name.to_ascii_uppercase().as_str() {
            "SYSTEMROOT" => Some(r"C:\Windows".to_owned()),
            "NVM_SYMLINK" => Some(r"C:\nvm4w\nodejs".to_owned()),
            _ => None,
        };
        let registry = [
            r"%SystemRoot%\system32;C:\Program Files\nodejs\;.;tools".to_owned(),
            r"%NVM_SYMLINK%;C:\program files\NODEJS;%UNKNOWN%\bin;C:\50%\bin;C:\new".to_owned(),
        ];
        assert_eq!(
            added(r"c:\windows\System32\;C:\Git\cmd", &registry, &lookup),
            [r"C:\Program Files\nodejs\", r"C:\nvm4w\nodejs", r"C:\new"]
        );
        assert!(added(r"C:\a", &[r"c:\A\".to_owned()], &lookup).is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn the_registry_path_is_read_and_a_missing_name_is_none() {
        assert!(read(Hive::Machine, "Path").is_some_and(|p| p.to_lowercase().contains("system32")));
        assert_eq!(read(Hive::User, "GOAT2_TEST_NO_SUCH_VARIABLE"), None);
        refresh();
        assert_eq!(missing_here(), Vec::<String>::new());
    }
}
