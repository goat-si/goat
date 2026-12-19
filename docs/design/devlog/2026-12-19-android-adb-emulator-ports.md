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

