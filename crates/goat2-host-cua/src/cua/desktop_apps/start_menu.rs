//! Windows side of the zero-prompt `@` picker listing, installed apps: the Start Menu
//! shortcuts (`.lnk`) that point at an `.exe`.
//!
//! IDs follow goat-cu's Windows driver (`platform-windows/src/win32/installed_apps.rs` at the
//! pinned commit): a Start Menu app's id is its resolved `.exe` path, which the driver's
//! `launch_app` runs through ShellExecuteEx, so an entry picked here is what `screen.app()`
//! launches. The driver resolves shortcuts through COM (`IShellLinkW`); this reads the same
//! fields straight from the file ([MS-SHLLINK]) so the listing needs no COM apartment and no
//! process. Packaged (UWP) apps are not listed: finding them needs WinRT's PackageManager.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::{InstalledAppInfo, MAX_DIR_ENTRIES};

/// Most shortcuts kept from one scan (both Start Menu roots together).
const MAX_SHORTCUTS: usize = 2_000;
/// Deepest sub-folder below a Start Menu `Programs` root that is scanned.
const MAX_SCAN_DEPTH: usize = 4;
/// Largest `.lnk` file read (real shortcuts are a few KiB).
const MAX_LNK_BYTES: u64 = 256 * 1024;

const HEADER_SIZE: usize = 0x4C;
const LINK_CLSID: [u8; 16] = [
    0x01, 0x14, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46,
];
const HAS_LINK_TARGET_ID_LIST: u32 = 0x0000_0001;
const HAS_LINK_INFO: u32 = 0x0000_0002;
const HAS_NAME: u32 = 0x0000_0004;
const HAS_RELATIVE_PATH: u32 = 0x0000_0008;
const HAS_WORKING_DIR: u32 = 0x0000_0010;
const HAS_ARGUMENTS: u32 = 0x0000_0020;
const HAS_ICON_LOCATION: u32 = 0x0000_0040;
const IS_UNICODE: u32 = 0x0000_0080;
const FORCE_NO_LINK_INFO: u32 = 0x0000_0100;
const HAS_EXP_STRING: u32 = 0x0000_0200;
const VOLUME_ID_AND_LOCAL_BASE_PATH: u32 = 0x0000_0001;
const ENVIRONMENT_VARIABLE_BLOCK: u32 = 0xA000_0001;
const ENVIRONMENT_VARIABLE_BLOCK_SIZE: usize = 0x314;

/// What one shortcut points at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LnkTarget {
    /// The target path, environment variables expanded.
    pub path: String,
    /// True when the shortcut passes command-line arguments to the target.
    pub has_arguments: bool,
}

/// Reads a shortcut's target: the environment-variable target (`%windir%\notepad.exe`) when
/// the link has one and every variable expands, else the LinkInfo local path. `None` for a
/// file that is not a shell link or has no local target (advertised MSI shortcuts, URLs).
pub(super) fn parse_lnk(
    bytes: &[u8],
    expand_var: &dyn Fn(&str) -> Option<String>,
) -> Option<LnkTarget> {
    if read_u32(bytes, 0)? as usize != HEADER_SIZE || bytes.get(4..20)? != LINK_CLSID {
        return None;
    }
    let flags = read_u32(bytes, 0x14)?;
    let mut pos = HEADER_SIZE;
    if flags & HAS_LINK_TARGET_ID_LIST != 0 {
        pos = pos.checked_add(2 + read_u16(bytes, pos)? as usize)?;
    }
    let mut local_path = None;
    if flags & HAS_LINK_INFO != 0 {
        let size = read_u32(bytes, pos)? as usize;
        let info = bytes.get(pos..pos.checked_add(size)?)?;
        if flags & FORCE_NO_LINK_INFO == 0 {
            local_path = link_info_local_path(info);
        }
        pos += size;
    }
    let unicode = flags & IS_UNICODE != 0;
    let mut has_arguments = false;
    for (flag, is_args) in [
        (HAS_NAME, false),
        (HAS_RELATIVE_PATH, false),
        (HAS_WORKING_DIR, false),
        (HAS_ARGUMENTS, true),
        (HAS_ICON_LOCATION, false),
    ] {
        if flags & flag == 0 {
            continue;
        }
        let chars = read_u16(bytes, pos)? as usize;
        if is_args {
            has_arguments = chars > 0;
        }
        pos = pos.checked_add(2 + chars * if unicode { 2 } else { 1 })?;
        if pos > bytes.len() {
            return None;
        }
    }
    let env_path = if flags & HAS_EXP_STRING != 0 {
        environment_target(bytes, pos).and_then(|raw| expand_env(&raw, expand_var))
    } else {
        None
    };
    let path = env_path.or(local_path)?;
    Some(LnkTarget {
        path,
        has_arguments,
    })
}

fn link_info_local_path(info: &[u8]) -> Option<String> {
    let header_size = read_u32(info, 4)? as usize;
    let info_flags = read_u32(info, 8)?;
    if info_flags & VOLUME_ID_AND_LOCAL_BASE_PATH == 0 {
        return None;
    }
    let unicode_offsets = if header_size >= 0x24 {
        Some((
            read_u32(info, 0x1C)? as usize,
            read_u32(info, 0x20)? as usize,
        ))
    } else {
        None
    };
    let (base, suffix) = match unicode_offsets {
        Some((base_off, suffix_off)) if base_off != 0 => (
            utf16_z(info.get(base_off..)?)?,
            if suffix_off != 0 {
                utf16_z(info.get(suffix_off..)?)?
            } else {
                String::new()
            },
        ),
        _ => {
            // A suffix offset of 0 means no suffix (MS-SHLLINK 2.3), as on the Unicode side.
            let suffix_off = read_u32(info, 0x18)? as usize;
            (
                ansi_z(info.get(read_u32(info, 0x10)? as usize..)?)?,
                if suffix_off != 0 {
                    ansi_z(info.get(suffix_off..)?).unwrap_or_default()
                } else {
                    String::new()
                },
            )
        }
    };
    let joined = base + &suffix;
    (!joined.is_empty()).then_some(joined)
}

/// The target of the `EnvironmentVariableDataBlock` in the extra data that starts at `pos`.
fn environment_target(bytes: &[u8], mut pos: usize) -> Option<String> {
    loop {
        let size = read_u32(bytes, pos)? as usize;
        if size < 8 {
            return None;
        }
        if read_u32(bytes, pos + 4)? == ENVIRONMENT_VARIABLE_BLOCK
            && size == ENVIRONMENT_VARIABLE_BLOCK_SIZE
        {
            let block = bytes.get(pos..pos + size)?;
            let unicode = utf16_z(block.get(8 + 260..)?).filter(|s| !s.is_empty());
            return unicode.or_else(|| ansi_z(block.get(8..8 + 260)?).filter(|s| !s.is_empty()));
        }
        pos = pos.checked_add(size)?;
    }
}

/// Expands every `%NAME%`; `None` when one is unknown (the path would be wrong).
fn expand_env(raw: &str, expand_var: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let end = after.find('%')?;
        let name = &after[..end];
        if name.is_empty() {
            out.push('%');
        } else {
            out.push_str(&expand_var(name)?);
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Some(out)
}

fn read_u16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn read_u32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn utf16_z(bytes: &[u8]) -> Option<String> {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&u| u != 0)
        .collect();
    String::from_utf16(&units).ok()
}

/// A NUL-terminated string in the system code page; non-ASCII bytes are read as Latin-1, which
/// is right for the Western code page and never invents a path separator.
fn ansi_z(bytes: &[u8]) -> Option<String> {
    let end = bytes.iter().position(|&b| b == 0)?;
    Some(bytes[..end].iter().map(|&b| b as char).collect())
}

/// The two Start Menu `Programs` roots, machine-wide first (the driver's order).
pub(super) fn start_menu_roots(
    program_data: Option<&Path>,
    app_data: Option<&Path>,
) -> Vec<PathBuf> {
    [program_data, app_data]
        .into_iter()
        .flatten()
        .map(|base| {
            base.join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
        })
        .collect()
}

/// Every Start Menu shortcut under `roots` whose target is an `.exe`, one per target (first
/// root wins), uninstallers left out.
pub(super) fn scan_start_menu(
    roots: &[PathBuf],
    expand_var: &dyn Fn(&str) -> Option<String>,
) -> Vec<InstalledAppInfo> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for root in roots {
        scan_dir(root, 0, expand_var, &mut seen, &mut out);
    }
    out
}

fn scan_dir(
    dir: &Path,
    depth: usize,
    expand_var: &dyn Fn(&str) -> Option<String>,
    seen: &mut HashSet<String>,
    out: &mut Vec<InstalledAppInfo>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .take(MAX_DIR_ENTRIES)
        .map(|e| e.path())
        .collect();
    paths.sort();
    for path in paths {
        if out.len() >= MAX_SHORTCUTS {
            return;
        }
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            if depth < MAX_SCAN_DEPTH {
                scan_dir(&path, depth + 1, expand_var, seen, out);
            }
            continue;
        }
        let is_lnk = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
        if !is_lnk || meta.len() > MAX_LNK_BYTES {
            continue;
        }
        let Some(name) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        let Some(target) = parse_lnk(&bytes, expand_var) else {
            continue;
        };
        let Some(exe_stem) = exe_stem(&target.path) else {
            continue;
        };
        if is_uninstaller(name) || is_uninstaller(&exe_stem) {
            continue;
        }
        if !seen.insert(target.path.to_lowercase()) {
            continue;
        }
        let mut aliases = vec![name.to_owned()];
        if !exe_stem.eq_ignore_ascii_case(name) {
            aliases.push(exe_stem);
        }
        out.push(InstalledAppInfo {
            name: name.to_owned(),
            bundle_id: Some(target.path.clone()),
            path: target.path,
            aliases,
            last_used_at: None,
            use_count: None,
        });
    }
}

/// The file stem of a Windows `.exe` path (`C:\Tools\Notepad++.exe` -> `Notepad++`).
pub(super) fn exe_stem(path: &str) -> Option<String> {
    let file = path.rsplit(['\\', '/']).next()?;
    let stem = file
        .len()
        .checked_sub(4)
        .filter(|&n| n > 0 && file.is_char_boundary(n) && file[n..].eq_ignore_ascii_case(".exe"))
        .map(|n| &file[..n])?;
    Some(stem.to_owned())
}

fn is_uninstaller(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.contains("uninstall") || lower.starts_with("unins0")
}

#[cfg(test)]
#[path = "start_menu_tests.rs"]
mod tests;
