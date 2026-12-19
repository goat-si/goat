# Android SDK tool discovery across layouts, PATH, Homebrew and per-OS defaults (#6582)

Base: `goat2` `17535a5d701e1a6e9b1bcf941db1becd39aca67b`.

## P: what is broken

- **Mac Studio:** a shut-down AVD is not listed because `avdmanager` is not under
  `$ANDROID_HOME/cmdline-tools/latest/bin/avdmanager` and exists only on the Homebrew path.
  Previously `android_env.rs` checked only `<root>/cmdline-tools/latest/bin` and `<root>/tools/bin`
  inside the single SDK root that supplied `platform-tools/adb`, never checked versioned
  `cmdline-tools/<ver>/bin`, `PATH`, or Homebrew prefixes, and never added `avdmanager`'s parent
  directory (or a split Homebrew `adb` / SDK `emulator` directory) to the `PATH` given to
  `expo-device-hub` and direct tool spawns. A split Homebrew `android-platform-tools` cask also
  left `sdk.emulator = None` when `emulator` lived in `~/Library/Android/sdk`, preventing GOAT's
  own `emulator -list-avds` fallback from running.
- **Mac mini:** the `goat2-host` service process has no `ANDROID_HOME` in its environment while the
  SDK lives in a custom folder under `$HOME`. Previously discovery only checked `ANDROID_HOME`,
  `ANDROID_SDK_ROOT`, `~/Library/Android/sdk`, and `adb` on `PATH` (requiring a `platform-tools/`
  grandparent), and when `adb` was not found, `platform_availability(Android)` returned a generic
  message that named neither the missing tool nor the places tried.

## P: decision on an explicit SDK path (environment / `service.env`, no new host setting)

Like #6576's decision for `ANDROID_ADB_SERVER_PORT`, this change uses the process environment
(`ANDROID_HOME` and `ANDROID_SDK_ROOT`) rather than adding a new `HostSettings` / Settings > Devices
field:

- Every `goat2-host` service (`launchd` on macOS, `systemd` on Linux, Task Scheduler on Windows)
  already loads `<data-dir>/service.env` at startup (`crates/goat2-host/src/main.rs`,
  `crates/goat2-host-service/src/service/env.rs`). `ANDROID_HOME` and `ANDROID_SDK_ROOT` are not
  protected keys there, so adding `ANDROID_HOME=/path/to/sdk` to `<data-dir>/service.env` and
  restarting the host persists across reboots and `goat2-host` service updates without editing the
  managed plist/unit.
- Desktop-launched hosts already import `ANDROID_HOME` and `ANDROID_SDK_ROOT` from the user's login
  shell (`apps/desktop/src/shell/DesktopShellEnvironment.ts`), and `PATH` discovery now also derives
  the SDK root from `adb`, `emulator`, or `avdmanager` when any of their folders is on `PATH`.
- Adding a persisted host setting would cross the lane's `crates/goat2-host-device` write scope and
  require contract + schema changes (`crates/goat2-contracts`, `packages/contracts`), person-only
  access classification (`SETTINGS_ACCESS` / `PERSON_ONLY_KEYS` because an SDK path controls which
  binaries the host executes), remote-settings plumbing, and web UI + screenshot evidence. If a
  Settings > Devices UI field is later wanted for non-CLI setup, it should follow those settings
  rules as a dedicated person-only setting.
- When a tool cannot be found, the host status names the tool, reports whether `ANDROID_HOME` and
  `ANDROID_SDK_ROOT` were set, lists every SDK/Homebrew location and `PATH` tried, and instructs
  service operators to add `ANDROID_HOME=/path/to/sdk` to `<data-dir>/service.env` and restart the
  host.

## B: change (`233fee90ed`, P2 unwrap cleanup `557bea8d49`)

- `crates/goat2-host-device/src/device/android_env.rs`:
  - `discover_android_sdk` / `discover_android_sdk_with` searches `ANDROID_HOME`, `ANDROID_SDK_ROOT`,
    per-OS defaults (`~/Library/Android/sdk`, `~/Android/Sdk`, `~/Android/sdk` on macOS;
    `~/Android/Sdk`, `~/Android/sdk`, `/opt/android-sdk`, `/usr/lib/android-sdk` on Linux;
    `%LOCALAPPDATA%\Android\Sdk`, `%ProgramFiles%\Android\android-sdk`,
    `%ProgramFiles(x86)%\Android\android-sdk` on Windows), Homebrew prefixes (`HOMEBREW_PREFIX`,
    `/opt/homebrew`, `/usr/local`, `/home/linuxbrew/.linuxbrew`), and safe `PATH` folders (deriving
    candidate SDK roots from `adb`, `emulator`, or `avdmanager`, plus standalone `adb` fallback
    without exporting a bogus `ANDROID_HOME`).
  - `avdmanager` checks `cmdline-tools/latest/bin`, then versioned `cmdline-tools/<ver>/bin` sorted
    numerically newest-first (`19.0 > 12.0 > 9.0`), then legacy `tools/bin`, then other candidate
    SDK roots, then `PATH` and Homebrew `bin` dirs.
  - `device_host_env_overrides_os` prepends the discovered parent directories of `adb`, `emulator`,
    and `avdmanager` to `PATH` (and exports `ANDROID_HOME`/`ANDROID_SDK_ROOT` only when a real SDK
    root was found), plus Homebrew OpenJDK fallback for `JAVA_HOME` on macOS.
  - `AndroidSdkDiscovery::missing_tool_message(AndroidTool)` formats actionable not-found diagnostics
    naming the missing binary, env hint state, paths tried, `PATH` summary, and `service.env`
    guidance.
  - #6576's `adb_server_addr` and `emulator_port.rs` remain untouched.
- `crates/goat2-host-device/src/device/toolchain.rs`: `platform_availability(Android)` surfaces
  `missing_tool_message(AndroidTool::Adb)`.
- `crates/goat2-host-device/src/device/operations.rs`: appends actionable missing-tool details for
  missing `avdmanager`, `adb`, or `emulator` when hub or direct discovery fails.
- `crates/goat2-host-device/src/device/android_adb.rs`: invokes discovered `adb` / `emulator`
  binaries directly (falling back to bare names).
- `crates/goat2-host-device/src/device/emulator_disk_cleaner_probe.rs`: surfaces
  `missing_tool_message(AndroidTool::AvdManager)` when `avdmanager` is absent.
- `crates/goat2-host-device/src/device/service_sessions.rs`: refreshes `state.hosts` summary even
  when `readiness_if_supported` returns `None`, so `device.list` always carries fresh platform
  availability reasons.
- `crates/goat2-host-device/src/device/android_env_tests.rs`: unit tests for Mac Studio, Mac mini,
  split Homebrew + SDK, versioned `cmdline-tools`, `ANDROID_HOME`/`ANDROID_SDK_ROOT` precedence,
  per-OS defaults (macOS/Linux/Windows), standalone `adb`, missing-tool messages, and unsafe
  relative `PATH`/`HOMEBREW_PREFIX` rejection (plus existing `android_env` tests moved out so
  `android_env.rs` stays under the 1000-line ratchet at 929 lines).

## C: checks

- Red-first (`1736d10c90`): `cargo test -p goat2-host-device --lib --no-fail-fast -- discovery_tests android_platform_availability_reports_missing_adb_and_places_tried hub_avdmanager_failure_reports_missing_avdmanager_places_tried` -> 10 failed, 1 passed (security negative).
- Green (`557bea8d49`, Linux x86_64):
  - `cargo fmt --check -p goat2-host-device` -> exit 0
  - `cargo clippy -p goat2-host-device --all-targets -- -D warnings` -> exit 0
  - `cargo test -p goat2-host-device --no-fail-fast` -> 379 passed, 0 failed, 1 ignored
  - `git diff --check goat2..HEAD` -> exit 0
  - `python3 scripts/check-layers.py --manifests` -> ok, 74 crates, 0 without a layer, 0 layer violations
  - `node scripts/check-discipline.ts goat2 HEAD` -> 0 findings

## Review

- Round 1 C-Gate review (`thr_52a5a833a504841999dae9165b48f2a2`, Antigravity `gemini-4-neon`,
  head `233fee90ed`): `APPROVE` (0 P0, 0 P1, 3 P2, 4 P3). Fixed the key P2 before finalizing:
  replaced 2 production `.unwrap()` calls in `android_env.rs` root selection with an exhaustive
  tuple match (`557bea8d49`, 0 new `rust-production-unwrap-expect` hits).

## NOT RUN

- Live macOS verification on Mac Studio after the next Nightly: confirm `device.list` lists the
  shut-down AVD when `avdmanager` exists only on Homebrew (`/opt/homebrew/bin/avdmanager`) and is
  absent under `$ANDROID_HOME/cmdline-tools/latest/bin`.
- Live macOS verification on Mac mini after the next Nightly: confirm `device.list` reports the
  missing `adb` tool, `ANDROID_HOME (unset)`, every tried path, and `<data-dir>/service.env`
  guidance when `ANDROID_HOME` is unset, and finds the custom home SDK once `ANDROID_HOME` is added
  to `<data-dir>/service.env` (and the host service restarted) or once a custom SDK tool dir is on
  the service's `PATH`.
- macOS and Windows native compilation and test runs of `goat2-host-device` (Linux unit tests
  exercised fake macOS/Linux/Windows layouts only).
- `pnpm check:ratchets` (clone has no `node_modules`; verified line counts <= 1000 for
  `android_env.rs` and `android_adb.rs` and 0 added production `.unwrap()`/`.expect(` manually;
  PR Fast Gate + `ci:rust-test` / `ci:rust-full` will run once the coordinator adds labels after
  the release freeze).
