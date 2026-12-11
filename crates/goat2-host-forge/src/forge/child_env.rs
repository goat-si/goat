//! Environment every forge child keeps after `env_clear()` (fuck-powershell child-env-missing-systemroot).
//!
//! A Windows child started with a cleared environment and no `SystemRoot` fails deep inside the OS: Winsock
//! cannot load its providers and CryptoAPI / CNG cannot find their DLLs, so gh (Go) or az (Python) report a TLS,
//! DNS or socket error instead of doing their work. Each forge site that clears the environment forwards an
//! allowlist, and every one of those lists carries [WINDOWS_BASE_ENV] (looked up with `std::env::var_os`, which is
//! case-insensitive on Windows; on Unix none of these is normally set, so nothing more is forwarded).

/// Windows variables a cleared child needs to start, reach the network and find its own config.
pub const WINDOWS_BASE_ENV: [&str; 12] = [
    "SystemRoot",
    "windir",
    "SystemDrive",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "ProgramData",
    "HOMEDRIVE",
    "HOMEPATH",
    "PATHEXT",
    "TEMP",
    "TMP",
];

/// Variables a forge child that runs a provider's git or CLI keeps after `env_clear()` (native GitHub
/// git children and provider status probes).
pub(crate) const ALLOWED_ENV_VARS: &[&str] = &[
    "PATH",
    "HOME",
    "TMPDIR",
    "TEMP",
    "TMP",
    "LANG",
    "LC_ALL",
    "SYSTEMROOT",
    "WINDIR",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "HOMEDRIVE",
    "HOMEPATH",
    "PROGRAMDATA",
    "SYSTEMDRIVE",
    "COMSPEC",
    "PATHEXT",
];

#[cfg(test)]
mod tests {
    use super::WINDOWS_BASE_ENV;

    fn missing(list: &[&str]) -> Vec<&'static str> {
        WINDOWS_BASE_ENV
            .iter()
            .filter(|key| !list.iter().any(|kept| kept.eq_ignore_ascii_case(key)))
            .copied()
            .collect()
    }

    // R-FP-8a: gh for PR actions (forge/host.rs) cleared its environment and kept only Unix keys.
    #[test]
    fn every_cleared_forge_child_keeps_the_windows_base_environment() {
        let lists: [(&str, &[&str]); 4] = [
            ("gh actions", &super::super::host::GH_ENV_ALLOWLIST),
            (
                "gh credentials",
                super::super::cli_credentials::ENV_ALLOWLIST,
            ),
            (
                "az credentials",
                super::super::azure_credentials::ENV_ALLOWLIST,
            ),
            ("forge git and status children", super::ALLOWED_ENV_VARS),
        ];
        for (site, list) in lists {
            assert_eq!(
                missing(list),
                Vec::<&str>::new(),
                "{site} drops Windows base variables"
            );
        }
    }
}
