# Android adb server port and emulator console port on Windows (#6553)

Base: `origin/goat2` `63c88f8a41e4e941fc49f89e21f1c03b4302be98`. Lane worktree on DESKTOP-7ITA50E (Windows 11, WHPX).

## P: what is broken

- On DESKTOP-7ITA50E a CefSharp subprocess of L-Connect has an outbound socket bound to local TCP 5037
  (state Bound, 0.0.0.0:5037). Nothing listens there, but adb cannot bind its server, so every `adb` call on the
  default port prints "could not read ok from ADB Server ... failed to start daemon".
- Windows excludes TCP 5489-5588 and 5589-5688 (`netsh int ipv4 show excludedportrange protocol=tcp`), which covers
  every console port expo-device-hub 0.19.1 tries (`free-emulator-port.js`: even ports 5554-5682, chosen only from
  the serials adb lists, never checked with a bind).
- GOAT's adb calls: the CLI (`android_adb.rs`, `actions.rs` `run_direct_command`, keep-awake, disk cleaner),
  the hub child and its `adb`/`emulator` children, and the agent-iphone sidecar (`goat2-phone`
  `resolve_adb_server_addr`, `--adb-addr`) all take the server from the process environment
  (`ANDROID_ADB_SERVER_PORT`, `ADB_SERVER_SOCKET`). One reader does not: the presence watcher in
  `device/mod.rs` `adb_server_devices` connects to `127.0.0.1:5037` directly.
- `device.open` of an AVD goes through the hub's `/api/devices/boot`, whose port pick fails twice here: it lists
  devices first (adb on the broken port: "Failed to allocate an emulator port for goat-dev"), and with a working adb
  server it would still pick 5554, which Windows refuses ("too many emulator instances").
- GOAT only consults its own `adb devices -l` when the hub's `avdmanager` failed, so a hub whose adb listing
  failed leaves a running emulator listed as its AVD with `booted:false`.

## P: decision on the adb server port (environment, no setting)

The GOAT 2 host on Windows is the scheduled task `\GOAT 2\goat2-host` (logon trigger, Interactive logon,
Limited run level; the host's parent is the Task Scheduler svchost). Probe on this PC: a User environment
variable set after logon with `[Environment]::SetEnvironmentVariable(..., 'User')`, then a scratch task with the
same principal started with `Start-ScheduledTask`, printed the new value (the scratch task and variable were
removed afterwards). So the host service receives `ANDROID_ADB_SERVER_PORT` the next time it starts, the same
way adb, the emulator and Android Studio read it. A host setting would add a contract, a Settings field and
an injection path into every adb child for no case the environment cannot cover, so this change uses the
environment only and the refusal tells the person how to set it.

## P: plan

1. One resolver for the adb server address (`android_env::adb_server_addr`): `goat2_phone`'s
   `resolve_adb_server_addr` (the sidecar already uses it), default `127.0.0.1:5037`. The presence watcher uses it.
2. Emulator console port (`device/emulator_port.rs`): even ports from 5554, skipping ports running emulators use;
   a port qualifies only when it and its adb port (+1) bind on 127.0.0.1, which also skips OS-excluded ranges. When
   the first usable port is the one the hub would pick, the hub boots as today (macOS, Linux and Windows with free
   default ports do not change). Otherwise `LocalDeviceHost` starts the emulator itself with the hub's arguments
   and `-port <p>`, and waits (bounded, 180 s, like the hub) until adb lists `emulator-<p>` online or the
   process exits.
3. Attach: when the hub reports that its `adb devices -l` failed, GOAT lists adb itself on the configured server,
   so a running emulator appears booted under its serial and `device.open`/`screen.phone()` attach to it.
4. Refusals: no usable console port names the ranges tried and why each failed (excluded or reserved, in use, used by
   a running emulator). An adb failure names the server port and why it is unusable (in use by another program,
   excluded, answering but not adb) and how to set `ANDROID_ADB_SERVER_PORT` for the host.

Tests first: resolver, port plan (fake bind probe: excluded 5554-5688 gives 5690; free ports keep the hub), the
refusal text, the hub adb failure fallback, and the adb server diagnosis.

## B: change (`79e470b4f4`)

- `device/android_env.rs`: `adb_server_addr()` resolves the adb server the way adb does (`ADB_SERVER_SOCKET`, then
  `ANDROID_ADB_SERVER_PORT`, then 127.0.0.1:5037); a value GOAT cannot follow (not a port, not a loopback `tcp:`
  socket) is an error naming the variable and value. `split_emulator_args` gives the argv the hub's parser gives.
- `device/mod.rs`: the presence watcher asks the configured server (`host:devices`) instead of 127.0.0.1:5037.
- `device/emulator_port.rs` (new): `plan_console_port` tries even ports 5554-5998, skipping running emulators' ports,
  and takes a port only when it and its adb port bind on 127.0.0.1. The hub's own pick (first unused even port in
  5554-5682) that binds keeps the hub boot; anything else is `Own(port)`. No usable port: a refusal grouping the
  ports by reason. `start_emulator_on_port` starts the emulator with the hub's arguments, `-port <p>` and the
  hub's `EXPO_DEVICE_HUB_EMULATOR_EXTRA_ARGS`, output to `<data>/device/emulator-<p>.log`, its own process group on
  Unix, and waits at most 180 s for adb to list `emulator-<p>` online running that AVD; an early exit quotes the end of
  the log and adds the adb server diagnosis.
- `device/host.rs`: `DeviceHost::boot_device` (default: the hub, so `FakeDeviceHost` and every existing test keep
  the hub path); `LocalDeviceHost` plans the console port for Android emulators and serialises its own boots
  (`direct_boot_lock`, plan again under the lock). `device/local_host.rs` keeps the extra args the hub got.
- `device/operations.rs`: GOAT lists adb itself whenever the hub reports any `[android-utils]` failure (the hub drops
  its whole Android list then), a running emulator replaces its AVD's stopped entry, and a failed listing or a hub
  boot that failed on the adb server says which server port failed and why (`android_adb::adb_server_problem`:
  connect plus `host:version`, else a bind probe). An adb setting GOAT cannot follow is named on every list.
- `device/service_sessions.rs`: `device.open` refuses Android on such a setting, so no adb client falls back to
  another server.

## C: checks

- Red first (`5ee149bf4f`, stubs keeping the old behaviour): 6 of the new tests failed:
  `adb_server_addr_follows_the_environment_adb_reads` (left "127.0.0.1:5037", right "127.0.0.1:15037"),
  `excluded_default_range_moves_to_the_first_port_that_binds` (Hub(5554), wanted Own(5690)),
  `a_console_port_whose_adb_port_is_taken_is_skipped`, `no_usable_port_names_every_range_and_why`,
  `any_android_discovery_failure_of_the_hub_lists_adb_directly`, `adb_server_check_names_the_port_and_why`.
- Windows, DESKTOP-7ITA50E, head `79e470b4f4`: `cargo fmt --check -p goat2-host-device` exit 0;
  `cargo clippy -p goat2-host-device --all-targets -- -D warnings` exit 0;
  `cargo test -p goat2-host-device --no-fail-fast -- --skip simulator_threshold_compares_fractions_of_a_second_exactly`:
  312 passed, 0 failed, 1 ignored.
- The skipped test fails on Windows on the base `63c88f8a41` too (same assertion, `SystemTime` has 100 ns ticks on
  Windows); it is an iOS Simulator cleaner test this change does not touch.
- `scripts/disk-preflight.sh`: ok (764-781 GB free); `kache doctor`: all checks passed (kache 2.5.0).

## C: runtime on DESKTOP-7ITA50E (dev goat2-host `79e470b4f4`)

Scratch data home under `~/.cache/goat2/scratch/goat6553`, its own port (`GOAT2_HOST_PORT=0`), an allowlisted
environment (no GOAT variables of the live host), never the installed GOAT 2 or its data. The calls went through the
host's own `goat` MCP server, handed to a scratch ACP agent of a scratch thread. adb server: `-P 15037`.

With `ANDROID_ADB_SERVER_PORT=15037`:

```
device.list                      emulator-5690 goat-dev booted=true   (left running by an earlier run)
device.open emulator-5690        ok, attached by serial (2.3 s, no boot)
device.close shutdown            ok
device.list                      goat-dev booted=false
device.open goat-dev             ok, emulator-5690 booted=true (13.7 s; 5554-5688 are excluded, GOAT started it on 5690)
device.list                      emulator-5690 goat-dev booted=true, open: emulator-5690
screen.run screen.phone("emulator-5690"):
  phone_bind confirmed, phone_claim_control confirmed (controlEpoch 2)
  phone_observe confirmed (14 elements: At a glance, Gmail, Photos, YouTube, Phone, Messages, ...)
  phone_tap @e5 "Photos" confirmed (input delivery 151 ms)
  phone_observe confirmed (Photos app: "No Photos", "Search")
  phone_press home confirmed, phone_release_control confirmed (released, controlEpoch 3)
```

Without the variable (adb's 5037 held by another program):

```
device.list   goat-dev booted=false, detail: ... failed to start daemon ...
              Could not list Android devices (adb devices -l).
              The adb server port 5037 (127.0.0.1:5037) cannot be used: access denied: the operating system excludes or
              reserves it, or another program holds it exclusively (on Windows `netsh interface ipv4 show
              excludedportrange protocol=tcp` lists the excluded ranges). Set ANDROID_ADB_SERVER_PORT to a free port in
              the environment the GOAT host starts with (on Windows a User environment variable, then restart the GOAT 2
              host), or free port 5037.
device.open goat-dev (while emulator-5690 ran, unseen on 5037): launch_failed
              The emulator process for goat-dev on console port 5692 exited (exit code: 1) before adb listed
              emulator-5692 online. The emulator said: ... FATAL | Running multiple emulators with the same AVD is an
              experimental feature. ... + the same adb server port 5037 paragraph.
```

With `ANDROID_ADB_SERVER_PORT=abc`: `device.list` names "ANDROID_ADB_SERVER_PORT=abc is not a port number between 1
and 65535 ..." once; `device.open` is refused with the same text (`unavailable`, not retryable).

The emulator GOAT started was shut down at the end (`device.close {shutdown:true}`); the scratch hosts and their
agent-iphone sidecars were stopped.

## Review

- Plan audit (gpt-6.1-terra xhigh): P1 a setting GOAT cannot follow must be refused, not defaulted; P1 the own adb
  listing must cover every hub Android failure. Both folded into the plan and tests.
- Round 1 (gpt-6.1-terra xhigh, `7e6ded9b9e`): CHANGES. P1 two direct boots could take one port and the loser could
  report the winner's serial: fixed with `direct_boot_lock`, a second plan under it and the AVD name check. P1 a
  failed direct boot lost the emulator's reason: fixed with the log file and its tail. P1 an unusable adb setting
  could split clients: named on every list (round 2 made `device.open` refuse it).
- Round 2 (gpt-6.1-terra xhigh, `47dbf200c3`): CHANGES. P1 reported but not refused: `device.open` refuses Android
  (`c716ba468b`). P2 a long last log line: quoted from its end. Last round.

## Open points (fix forward)

- The agent-iphone sidecar's own resolver (`crates/goat2-phone/src/adb_addr.rs`, unchanged) still treats an invalid
  value as the default; `device.open` now refuses Android first, so no device reaches it that way.
- A direct boot does not seed the hub's camera placeholders (`cameraFeeds.seedPlaceholders`/`launchArgs`); the
  emulated cameras from the extra args remain.
- The hub path trusts the hub to pick the port GOAT checked; the hub lists adb again before it picks, so a list that
  changed in between could make it choose another port.
- The AVD name check does not tell GOAT's emulator from another one of the same AVD that won the port (the emulator
  refuses a second instance of one AVD without `-read-only`).
- `<data>/device/emulator-<p>.log` is overwritten on the next boot of that port and not bounded while the emulator runs.
- Seen while proving, not caused here: a hard-killed host left its agent-iphone sidecar running on Windows; an
  observe right after a tap that opened the launcher search was refused `surface_metadata_invalid` (nothing sent).

NOT RUN: Linux and macOS compile and tests of goat2-host-device (Fast CI with `ci:rust-test` and `ci:rust-full` on
the PR). NOT RUN: two concurrent direct boots on a real machine (unit-level plan only). NOT RUN: a physical Android
phone on a non-default adb server.


