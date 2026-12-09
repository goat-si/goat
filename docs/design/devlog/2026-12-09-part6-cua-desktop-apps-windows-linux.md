# Part 6: cross-OS computer use, `@` picker app listing on Windows and Linux

Status: built and checked on macOS; Windows and Linux runs recorded below.

## Audit (what was already cross-OS)

Read on `origin/goat2` `3676f7f336`:

- Engine construction: `crates/goat2-host/src/server.rs` builds `CuaAppEngine` whenever
  `cua::status::serves()`, which is true on macOS, Windows and Linux.
- Driver launch and lifecycle: `crates/goat2-host-cua/src/cua/driver.rs` `start_mcp_stdio` has
  Windows (Job Object attached before MCP initialize) and Linux (process group, display and
  Wayland env hydration) branches; provisioning (`provision.rs`) verifies Windows and Linux
  driver archives.
- Readiness: `permissions.rs` `probe_platform_preflight` answers Windows secure desktop and Linux
  display / D-Bus / Wayland blocking codes; `status.rs` `panes_for_os` avoids macOS URLs.

The one path still gated to macOS was the composer `@` picker listing
(`crates/goat2-host-cua/src/cua/desktop_apps.rs`): `serves()` was `cfg!(target_os = "macos")`,
so `host_status.desktopApps` was false and the picker hidden; the live snapshot was empty and
`resolve_unavailable_reason` answered `unsupported_platform` on Windows and Linux.

## Change

- `desktop_apps/start_menu.rs`: Start Menu `.lnk` files under `%ProgramData%` and `%APPDATA%`,
  read in pure Rust per MS-SHLLINK (LinkInfo local path, environment-variable target block).
  One row per `.exe` target; uninstallers skipped. ID = the `.exe` path, as goat-cu's Windows
  driver lists it (`platform-windows/src/win32/installed_apps.rs` at the pinned
  `b72c2585d99`), which its `launch_app` runs through ShellExecuteEx.
- `desktop_apps/win_windows.rs`: visible, unowned, uncloaked, titled top-level windows via
  user32/dwmapi (hand-written FFI like `driver/win_process.rs`), grouped per process with the
  foreground app; shell hosts (`ApplicationFrameHost.exe` and kin) left out.
- `desktop_apps/xdg.rs`: XDG desktop entries (user scope first; `Hidden=true` in user scope hides
  the system entry; `NoDisplay`, `OnlyShowIn`/`NotShowIn`, `TryExec` honoured; `Name[ll_CC]` for
  the message locale) and this user's `/proc` processes matched by `exe` (then `comm`) to an
  entry's program; launcher programs (`env` is unwrapped; `sh`, `flatpak`, `sudo`...) never
  match. ID = the desktop file id, as goat-cu's Linux driver lists and launches it.
- `serves()` is true on all three OSes; only macOS gates the listing on grants, since Windows
  and Linux have none the listing could read and their session readiness is reported by
  computer use status.
- `manifest.rs`: the Windows and Linux settings apps (`SystemSettings.exe`, `control.exe`,
  `gnome-control-center` / `org.gnome.Settings`, KDE `systemsettings`) are protected like
  macOS System Settings. Found by the Linux live run listing GNOME Settings as a target; added
  through `PROTECTED_EXECUTABLES` and the name pattern (the bundle-id lists mirror Swift and
  stay unchanged).

Not listed: packaged (UWP) Windows apps (finding them needs WinRT PackageManager) and Linux
window titles / frontmost app (needs the display server).

## Verification

- Red first: `unavailable_reason_covers_all_degraded_states` flipped to expect Windows/Linux
  availability failed on the old code (`UnsupportedPlatform`), passes now. The new
  `launched_program` test caught `env -u NAME` being read as the program.
- macOS: `cargo test -p goat2-host-cua` 720 passed, 0 failed, 7 ignored;
  `cargo clippy -p goat2-host-cua --all-targets -- -D warnings` clean; `cargo fmt --check` clean;
  `pnpm check:ratchets` pass (allowlist entry for the launcher name list, like `manifest.rs`);
  `python3 scripts/v1-lift.py --check` 0 problems.
- Linux (lidge, x86_64, at `43d3a33878`): `desktop_apps` 20 passed; live listing 53 apps, 1
  running, 25 ms; clippy `-D warnings` clean; full crate 702 passed, 0 failed.
- Windows (x86_64, at `43d3a33878`): live listing 107 apps, 5 running with 5 window titles,
  1.05 s cold (the Start Menu scan is then cached for 30 s). It found two defects, both fixed
  after: the XDG module was built into Windows tests (POSIX path assertions; now built only on
  Linux and Unix tests) and `GetWindowThreadProcessId` was declared with a pointer window
  handle while `uipi.rs` declares `isize` (`clashing_extern_declarations`; now `isize`).
