//! `agent-iphone serve` arguments for the supervised daemon.

use std::path::Path;

/// Builds `agent-iphone serve` CLI arguments, forwarding `--adb-addr` whenever a loopback ADB
/// server endpoint is configured via `ADB_SERVER_SOCKET` / `ANDROID_ADB_SERVER_PORT` (#5820). The
/// person's Phone Use guard choices add `guard_args` ([goat2_phone::PhoneGuardToggles::serve_args]).
pub(crate) fn build_serve_args(
    socket_path: &Path,
    token_path: &Path,
    dex: Option<&Path>,
    adb_addr: Option<&str>,
    guard_args: &[&str],
) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = vec![
        "serve".into(),
        "--socket".into(),
        socket_path.as_os_str().to_os_string(),
        "--token-file".into(),
        token_path.as_os_str().to_os_string(),
        "--ws-port".into(),
        "0".into(),
    ];
    if let Some(dex) = dex {
        args.push("--dex-path".into());
        args.push(dex.as_os_str().to_os_string());
    }
    if let Some(addr) = adb_addr {
        args.push("--adb-addr".into());
        args.push(addr.into());
    }
    args.extend(guard_args.iter().map(Into::into));
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guards_stay_off_in_the_sidecar_unless_the_person_opted_in() {
        let args = |block: bool, curtain: bool| {
            let guards = goat2_phone::PhoneGuardToggles::new(block, curtain);
            build_serve_args(
                Path::new("/s"),
                Path::new("/t"),
                None,
                None,
                &guards.serve_args(),
            )
        };
        let has = |args: &[std::ffi::OsString], flag: &str| args.iter().any(|a| a == flag);
        let off = args(false, false);
        assert!(has(&off, "--allow-sensitive-apps") && has(&off, "--allow-flag-secure"));
        let on = args(true, true);
        assert!(!has(&on, "--allow-sensitive-apps") && !has(&on, "--allow-flag-secure"));
        assert!(has(&args(true, false), "--allow-flag-secure"));
        assert!(has(&args(false, true), "--allow-sensitive-apps"));
        assert!(!has(&args(false, true), "--allow-flag-secure"));
        assert_eq!(on[0], "serve");
    }
}
