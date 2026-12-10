# 2026-12-10 Linux computer use: one-click Install driver and honest pre-driver session checks

Lane CUA-Linux. Branch `goat2_cua-linux-install-ux` from `origin/goat2` `c7c64a0787a`.

## Problem (live on lidge, Nightly .3)

A Linux `goat2-host` without the pinned `cua-driver` told Settings > Computer use "This build of GOAT 2 has no
computer use driver" although `goat2 computer-use install-driver` could install it right there; there was no
Install driver button; and the Linux checklist read Unavailable for a working X11/GNOME desktop because it keyed
on `driver_unavailable`.

## Decisions

- Additive contract: `ComputerUsePermissions.driverState` (`installed` | `not_installed` | `missing`) and
  `linuxSession` (display server, session, AT-SPI, capture, input, `uinputWritable`); new closed ClientFrame
  `computer_use_install_driver {machine?}` answered with `computerUseDriverInstall {driverVersion, source}`.
- `not_installed` comes from `DriverMissingCause::NotInstalled` (Linux and unpackaged Windows), the only
  cause `install_pinned_driver` can fix. Other causes keep the old answer as `missing`.
- The install runs `driver_setup::install_pinned_driver` (SHA-256 verified, atomic, idempotent), never touches
  `computerUseEnabled`, runs outside the host command lock (review P1) and one at a time on its own lock.
  Refusals carry the typed summary only. Phones: LocalUiOnly. Pen 2: allowlisted, thread-control trust,
  mutating. No agent or MCP path.
- Linux session checks come from the existing session preflight snapshot, independent of a driver.
- The uinput tip uses a dedicated `uinput` group (create input devices only), not the `input` group.
- Found live: the pinned driver answers `accessibility_enabled_env` as a boolean, which failed the whole
  `check_permissions` parse ("driver did not answer" after every install). Lenient parse for that field and
  the two bus addresses.

## Verification

- RED first: status/probe tests (8) and the web UI test (4) failed before the change; the review-P1 lock test
  failed before the fix; the boolean-field test reproduced the live parse error.
- Mutation: removing the install's thread-control rule makes the two-host test fail.
- Live on lidge (scratch `goat2-host`, scratch data dir and port): before install `driverState: not_installed`,
  linuxSession x11 / ready / ready / ready / limited, `uinputWritable: false`; install over WebSocket fetched and
  verified `0.73.1-goat.9` in about 8 s; a repeat answered `verified_cache`; the next check found the driver
  in the same host process; after the parse fix the answer reads `state: ready`, `driverState: installed`.
- Load proof of the lock test: 50/50 with `RUST_TEST_THREADS=4` and 4 busy loops on 16 cores.

## Follow-ups (P2, fix forward)

- GOAT 1 tells apart an AT-SPI bus that answers but shows no app windows
  (`packages/v1/client-runtime/src/computerUseLinuxSetup.ts:97`); the new checklist has no empty-tree hint yet.
