# Windows updates that did not finish

Base `404f735b81`. Reproduced on Windows 11 (build 26200) as a standard user, with installs made from the published payloads of 0.1.0, `0.1.1-nightly.20261228.1` and `.2` under a separate installer identity and separate data folders.

## Confirmed causes

| # | What a person saw | Cause | Known or new |
|---|---|---|---|
| 1 | Desktop: the update is refused on every try | GOAT was started inside a Windows job that ends its processes on close and lets none leave. The #5903 handshake refuses correctly, and there was no other way to start the helper | A case #5903 did not cover |
| 2 | Desktop: the update waits 120 s, then stops with exit 2 | `aside-acp.exe` ships since `nightly.20261228.1` and was missing from the programs the helper ends | New |
| 3 | `goat2-host update --yes --restart-unmanaged` says "installed", exit 0, and the old server runs on | Without a scheduled task the Windows status did not name the running server, unlike systemd and launchd | New |
| 4 | `goat2 host restart` refuses in such a job | A server started there would end with the session, and there was no other way to start one | A case #4763 and #5892 did not cover |

A terminal open in the install folder gives installer exit 4, and the next try works once it is closed. An installer killed during the folder swap leaves the old version running, and the next try repairs it. A server that runs as the scheduled service updated correctly.

## Decisions

- Where a job lets no process leave, the desktop helper starts through `Win32_Process.Create` and a server or server updater starts as a one-shot scheduled task. A normal start is tried first in both cases.
- Before the old server stops, a harmless one-shot task must run and answer. Without that proof a server in such a job starts no updater, because the updater would end with the server it stops.
- A task gets the account's environment. If a proxy, certificate, release source, engine path or server setting is set only for the session, the restart is refused and the variable is named. No value is printed or stored.
- A stop that reports an error may still end the server. The updater waits up to 180 s for it and then starts the next one. A failed start through Task Scheduler is tried again.
- Uninstall removes the one-shot tasks of its own data folder.
- A server that already runs the target version is left alone, and the result says so. While it closes down its answer cannot be told from the next server's.
- A server the GOAT app owns (`ownerId`), also one kept in the background, is never replaced by the server updater. The app replaces it.
- Packaging stops when a shipped program is in none of the lists that say who ends it.
- `scripts/release/windows-update-e2e.ts` writes only names of its own, so it can run on a PC with GOAT installed.

## Evidence

- Restrictive job (`0x2000`), real payloads: the update from `nightly.20261228.1` to `.2` and then `goat2 host restart` succeeded. Project, thread and setting were kept and no task stayed registered. With a proxy set only for the session the update was refused and the old server kept its process.
- Each new host test was seen failing with its fix switched off.
- `cargo test -p goat2-host-service --lib` on Windows: two failures, both also on the base (`ocx_settings_paths_checks_opencodex_home_and_fails_closed_when_empty_or_relative`, `the_pen_installer_keeps_the_user_path_unexpanded`).

NOT RUN: administrator account, installing on arm64, a live Electron window or tray, the published setup under GOAT's own identity, Rust tests on macOS and Linux.

A server started as a task ends when the person signs out, as one started from a terminal does. It runs without administrator rights even when the old one had them.
