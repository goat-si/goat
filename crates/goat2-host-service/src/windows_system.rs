//! System tools by full path on Windows (#4763): a bare `powershell.exe`, `schtasks.exe` or `curl` is
//! looked up in the current folder and on PATH, so a planted `powershell.exe` (or Git for Windows'
//! OpenSSL curl ahead of the Schannel `curl.exe` that honors the Windows certificate store) would run
//! instead. Windows answers these from the system folder; other programs and every program on Unix
//! keep their name.

use std::path::{Path, PathBuf};

/// `program` under `system_dir` (the System32 folder) when it is one of the pinned system tools on
/// Windows; else `program` unchanged. Pure, tested on every OS.
#[must_use]
pub fn system_tool_for(program: &str, windows: bool, system_dir: &Path) -> String {
    if !windows {
        return program.to_owned();
    }
    let relative: &[&str] = match program.to_ascii_lowercase().as_str() {
        "powershell.exe" | "powershell" => &["WindowsPowerShell", "v1.0", "powershell.exe"],
        "schtasks.exe" | "schtasks" => &["schtasks.exe"],
        "curl.exe" | "curl" => &["curl.exe"],
        "tar.exe" | "tar" => &["tar.exe"],
        _ => return program.to_owned(),
    };
    let mut path = system_dir.to_path_buf();
    path.extend(relative);
    path.to_string_lossy().into_owned()
}

/// The program to start for `program` on this OS ([system_tool_for] with the System32 folder).
#[must_use]
pub fn system_tool(program: &str) -> String {
    if !cfg!(windows) {
        return program.to_owned();
    }
    system_tool_for(program, true, &system_dir())
}

/// The System32 folder from GetSystemDirectoryW, which reads no environment variable.
#[cfg(windows)]
fn system_dir() -> PathBuf {
    use std::os::windows::ffi::OsStringExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
    }
    let mut buffer = vec![0u16; 260];
    loop {
        // SAFETY: the buffer is writable for its whole length.
        let len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
        if len == 0 {
            return PathBuf::from(r"C:\Windows\System32");
        }
        if len < buffer.len() {
            return PathBuf::from(std::ffi::OsString::from_wide(&buffer[..len]));
        }
        buffer.resize(len + 1, 0);
    }
}

#[cfg(not(windows))]
fn system_dir() -> PathBuf {
    PathBuf::new()
}

/// Whether two path texts name one folder: on Windows ignoring case ([fold_windows_case]) and a
/// local verbatim `\\?\` prefix; elsewhere byte for byte (#4763). Pure, tested on every OS.
#[must_use]
pub fn same_path_text(a: &str, b: &str, windows: bool) -> bool {
    if !windows {
        return a == b;
    }
    #[cfg(windows)]
    {
        let plain = |s: &str| -> Vec<u16> {
            crate::service::task::plain_windows_path(Path::new(s))
                .to_string_lossy()
                .encode_utf16()
                .collect()
        };
        ordinal_equal_ignore_case(&plain(a), &plain(b))
    }
    #[cfg(not(windows))]
    {
        let fold = |s: &str| -> String {
            let plain = crate::service::task::plain_windows_path(Path::new(s));
            fold_windows_case(&plain.to_string_lossy())
        };
        fold(a) == fold(b)
    }
}

/// Windows' own case-insensitive ordinal comparison (the file system's rule), CompareStringOrdinal.
#[cfg(windows)]
fn ordinal_equal_ignore_case(a: &[u16], b: &[u16]) -> bool {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CompareStringOrdinal(
            a: *const u16,
            a_len: i32,
            b: *const u16,
            b_len: i32,
            ignore_case: i32,
        ) -> i32;
    }
    let (Ok(a_len), Ok(b_len)) = (i32::try_from(a.len()), i32::try_from(b.len())) else {
        return false;
    };
    // CSTR_EQUAL
    // SAFETY: both slices are readable for the lengths passed.
    unsafe { CompareStringOrdinal(a.as_ptr(), a_len, b.as_ptr(), b_len, 1) == 2 }
}

/// Upper-cases `text` one character at a time, keeping every character whose upper case is not a
/// single character: NTFS compares names through a one-to-one upper-case table, so `ß` never
/// becomes `SS` and `İ` never equals `i` with a combining dot. Pure, tested on every OS.
#[must_use]
pub fn fold_windows_case(text: &str) -> String {
    text.chars()
        .map(|c| {
            let mut upper = c.to_uppercase();
            match (upper.next(), upper.next()) {
                (Some(u), None) => u,
                _ => c,
            }
        })
        .collect()
}

/// Whether a recorded data dir (host.json or a /health answer) names `data_dir` on this OS.
#[must_use]
pub fn same_data_dir(recorded: Option<&str>, data_dir: &Path) -> bool {
    match (recorded, data_dir.to_str()) {
        (Some(recorded), Some(dir)) => same_path_text(recorded, dir, cfg!(windows)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_paths_compare_without_case_and_unix_paths_exactly() {
        let (a, b) = (r"C:\Users\Alice\.goat2", r"c:\users\ALICE\.GOAT2");
        assert!(same_path_text(a, b, true));
        assert!(same_path_text(a, &format!(r"\\?\{b}"), true));
        assert!(same_path_text(r"C:\Users\Ärger", r"c:\users\ärger", true));
        // One-to-one mappings only, as NTFS compares names: no multi-character folding.
        assert!(!same_path_text("C:\\İ", "C:\\i\u{307}", true));
        assert!(!same_path_text("C:\\straße", "C:\\STRASSE", true));
        assert!(same_path_text("C:\\straße", "C:\\STRAßE", true));
        // On Windows the OS answers (CompareStringOrdinal ignoring case); elsewhere the one-to-one fold.
        assert!(same_path_text("C:\\Ωmega", "c:\\ωMEGA", true));
        assert!(!same_path_text(a, r"C:\Users\Alicia\.goat2", true));
        assert!(!same_path_text(a, &format!(r"{a}\x"), true));
        assert!(!same_path_text(a, b, false));
        assert!(same_path_text(a, a, false));
        assert!(!same_data_dir(None, Path::new(a)));
        assert_eq!(
            same_data_dir(Some(b), Path::new(a)),
            cfg!(windows),
            "host_process follows this OS"
        );
    }

    #[test]
    fn windows_system_tools_resolve_under_system32_and_nothing_else_changes() {
        let sys = Path::new(r"C:\Windows\System32");
        let joined = |rel: &[&str]| {
            let mut p = sys.to_path_buf();
            p.extend(rel);
            p.to_string_lossy().into_owned()
        };
        assert_eq!(
            system_tool_for("powershell.exe", true, sys),
            joined(&["WindowsPowerShell", "v1.0", "powershell.exe"])
        );
        assert_eq!(
            system_tool_for("schtasks.exe", true, sys),
            joined(&["schtasks.exe"])
        );
        assert_eq!(system_tool_for("curl", true, sys), joined(&["curl.exe"]));
        assert_eq!(
            system_tool_for("CURL.EXE", true, sys),
            joined(&["curl.exe"])
        );
        assert_eq!(system_tool_for("tar", true, sys), joined(&["tar.exe"]));
        assert_eq!(system_tool_for("TAR.EXE", true, sys), joined(&["tar.exe"]));
        assert_eq!(
            system_tool_for("goat2-host.exe", true, sys),
            "goat2-host.exe"
        );
        for program in ["powershell.exe", "schtasks.exe", "curl", "tar"] {
            assert_eq!(system_tool_for(program, false, sys), program);
        }
        if !cfg!(windows) {
            assert_eq!(system_tool("curl"), "curl");
        }
    }

    #[cfg(windows)]
    #[test]
    fn system_dir_is_the_real_system32() {
        let dir = system_dir();
        assert!(dir.join("kernel32.dll").is_file(), "{}", dir.display());
        assert!(Path::new(&system_tool("powershell.exe")).is_file());
    }
}
