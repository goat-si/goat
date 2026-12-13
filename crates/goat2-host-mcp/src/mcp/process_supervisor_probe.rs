//! Safe cross-OS Python executable probe for local stdio MCP servers (PRD Part 2 §5).

use std::path::Path;

/// Reason why a candidate local Python executable was rejected before spawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PythonProbeRejection {
    /// Windows Store app execution alias stub (`...\AppData\Local\Microsoft\WindowsApps\python*.exe`).
    WindowsStoreAliasStub,
    /// Unconfigured macOS Command Line Tools shim (system python3 without installed CLT/Xcode).
    MacOsUnconfiguredCltShim,
    /// Executable path is empty or blank.
    EmptyPath,
}

/// Safe cross-OS check for a local Python MCP server executable BEFORE spawning it.
///
/// - Rejects Windows Store app execution alias stubs (`AppData\Local\Microsoft\WindowsApps\python*.exe`)
///   so spawning them never launches the Microsoft Store UI or hangs.
/// - Rejects the macOS system python3 shim when Command Line Tools / Xcode are not configured
///   (`macos_clt_configured = false`), preventing the macOS GUI CLT installer prompt.
pub fn validate_python_executable(
    path: &Path,
    is_macos: bool,
    macos_clt_configured: bool,
) -> Result<(), PythonProbeRejection> {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(PythonProbeRejection::EmptyPath);
    }

    let lowered = trimmed.replace('\\', "/").to_ascii_lowercase();
    if lowered.contains("/microsoft/windowsapps/")
        && let Some(file_name) = lowered.rsplit('/').next()
        && (file_name == "python"
            || file_name == "python.exe"
            || file_name == "python3"
            || file_name == "python3.exe"
            || file_name.starts_with("python3."))
    {
        return Err(PythonProbeRejection::WindowsStoreAliasStub);
    }

    let trimmed_path = Path::new(trimmed);
    if is_macos
        && !macos_clt_configured
        && trimmed_path.parent() == Some(Path::new("/usr/bin"))
        && trimmed_path.file_name().and_then(|n| n.to_str()) == Some("python3")
    {
        return Err(PythonProbeRejection::MacOsUnconfiguredCltShim);
    }

    Ok(())
}

/// Platform-aware convenience wrapper around [`validate_python_executable`].
pub fn probe_local_python_executable(path: &Path) -> Result<(), PythonProbeRejection> {
    #[cfg(target_os = "macos")]
    let clt_configured = Path::new("/Library/Developer/CommandLineTools")
        .join("usr")
        .join("bin")
        .join("python3")
        .exists()
        || Path::new("/Applications/Xcode.app/Contents/Developer")
            .join("usr")
            .join("bin")
            .join("python3")
            .exists();
    #[cfg(not(target_os = "macos"))]
    let clt_configured = true;

    validate_python_executable(path, cfg!(target_os = "macos"), clt_configured)
}
