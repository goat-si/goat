# Phone Use on by default (C4, owner 2026-12-08)

Owner directive: GOAT users drive devices through Phone Use instead of raw adb, Android Studio or Xcode, so device
support and agent device access start on for a fresh install.

## Decision

- `PersistedDeviceConfig` (`crates/goat2-host-device/src/device/config.rs`) defaults `enableDeviceSupport` and
  `enableAgentDeviceAccess` to `true`, both in `Default` and for a missing JSON field (`#[serde(default = "default_true")]`).
  `onboardingCompleted` and `blockSensitiveApps` stay `false`.
- A saved `false` stays `false` on reload. A missing `config.json` is a fresh install (on). A `config.json` that exists
  but cannot be read or parsed fails closed (both off), because it may hold a person's opt-out; before this change an
  unreadable file fell back to the defaults, which would now have meant on.
- Startup cost is unchanged: device support on means `DeviceHostStatus::Idle`; no hub, sidecar or usbmuxd poll starts
  before the first `device.list` / `device.open` / `screen.phone()`.
- Presence polling (usbmuxd/adb socket probes every 6 s, and the device list refresh that can start the hub) used to
  run whenever device support was on and anything subscribed to device events. The host's own phone-policy watcher
  subscribes at startup, so with the new default it would have polled on every host. C4 review (terra xhigh, P1)
  caught it: `DeviceService` now polls only after the first full device list (`discovery_requested`), and turning
  device support off clears that. Test: `fresh_default_does_no_discovery_until_devices_are_requested` (fails
  without the gate).
- Physical iPhones and Android phones still start read-only (`control_disabled`) until a person enables control per
  phone; unknown devices are `device_control_unapproved`. Simulators and emulators are allowed at once.
- Turning device support or agent access off (globally or per project via `projectAgentAccess`) still enforces
  `device_support_disabled` / `device_agent_access_disabled`.

## Copy

- Settings → Devices agent access lines and the settings search entry (9 locales) now say "On by default. Only a
  person can change this." instead of "Only a person can turn this on."
- Agent guides (phone-use skill, its reference, the builtin skill index, `catalog/device.json`) say device support and
  agent access are on by default and physical phones stay read-only until a person enables control for that phone.
- `packages/v1/contracts/src/settings.ts` keeps its GOAT 1 server-settings defaults: GOAT 2 reads device config from
  `<dataDir>/device/config.json` and nothing in GOAT 2 reads those v1 fields.

## Tests

- `config.rs` unit tests: fresh install on, missing fields on, explicit `false` kept, saved opt-out survives reload,
  unreadable file fails closed.
- `mod_tests.rs` `config_defaults_on_lazily_and_persists_atomically`: fresh service Idle with agent access allowed;
  saved opt-out reloads Disabled.
- `phone_policy_tests.rs` `fresh_default_config_readies_virtual_devices_and_keeps_physical_phones_read_only`.
- Tests that covered the disabled contract from a fresh service now turn it off explicitly
  (`test_support::disable_device_support` or `configure(enabled: false)`).

## Verification

On the Linux lane VM at `f6a59eaaa8` (code; this devlog commit adds docs only):

- `cargo test -p goat2-host-device -p goat2-host-core`: 1708 passed, 0 failed.
- `cargo test -p goat2-host-device -p goat2-contracts -p goat2-host-skills -p goat2-host-mcp-catalog -p goat2-host-screen` at
  `4359f8612d`: 1323 passed, 0 failed.
- `cargo clippy --locked --all-targets -p goat2-host-device -p goat2-host-core -p goat2-host-skills -p goat2-host-mcp-catalog -- -D warnings`: clean.
- `vitest run` `devicesSettingsPage.test.tsx`, `devicePanel.test.ts`: 35 passed.
- `pnpm check:ratchets`: pass. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- C4 review, Codex gpt-6.1-terra xhigh: round 1 P1 (presence polling before a request), fixed; round 2 APPROVE.

NOT RUN: `pnpm -r typecheck` (only JSON strings and one test string changed in TS land); macOS host run with real
usbmuxd/simulators; Windows; the full workspace suite.
