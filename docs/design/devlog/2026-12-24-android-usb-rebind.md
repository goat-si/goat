# Android phones that re-enumerate on USB: `device.open` and `screen.phone()`

## Goal

A physical Android phone on a loose cable leaves adb for one to three seconds. `device.open` and `screen.phone(id)` wait
that out. An unknown id is still refused at once, and an unplugged phone still fails with `device_not_found`.

## Baseline & Audit Evidence

Baseline 3c7479401e, 2026-12-24.

- Reported (owner, Galaxy Z Fold 4): adb's `transport_id` went from 693 to 695 within seconds. `device.open` failed with
  `not_found` three seconds after `device.list` showed the phone. Right after a successful open, `phone_bind` failed with
  `device_not_found` in 132 ms.
- Read in code: `DeviceService::open` listed once. The `device.open` tool lists before that and refused a missing id itself.
  `handle_bind` asked the sidecar for two listings back to back, with no pause between them.
- Observed (pinned sidecar 0.1.0 against a fake adb server): the sidecar reads adb again for every listing. It answers
  in 2 to 4 ms when the phone is absent, and it finds the phone again after 693, absent, 695. It asks adb for
  `host:transport:<serial>` and never for a transport id. There was no stale list and no stale handle.
- Observed in the same run: phones that are `offline`, `unauthorized` or `authorizing` are listed like usable ones, with the state
  only in `transport` (`adb_smart_socket_usb:offline`). A bind to one succeeded and failed later.

## Decisions

- **Who is waited for.** A phone GOAT lists, a phone a thread has open, one that left the list less than 30 s ago, or one adb
  names as `offline`, `connecting` or `authorizing`. Emulators, simulators and iPhones behave as before.
- **How long.** Pauses of 200, 300, 500, 800 and 1000 ms, and no more than 3 s. A bind also ends 500 ms before its cell does.
  In `device.open`, the listing that follows once adb has the phone back keeps its own limits. Cutting it off could delay
  control revokes that are queued behind it.
- **Two places in `device.open`.** The tool waits when its first listing misses the phone, and the service waits when its own
  does. Both wait in one call only when the phone drops twice.
- **Unauthorized** is refused with what the person has to do (`device_unauthorized`). A phone GOAT knows gets the wait first,
  because adb can say `unauthorized` for a moment while it exchanges keys.
- **Control.** A phone that leaves the list still loses its grant and lease. A bind has the host list a phone it knows but
  misses, so automatic USB control is back without a second `device.open`. The lease of an absent phone is released after
  the wait. A phone that adb still names keeps it.
- The bind asks the host through two new `PhoneAccessPolicy` methods, so `goat2-host-ports` and the tool dispatcher changed too.

## Verification

- New tests: `reconnect_tests.rs` (injected pause), `phone_rebind_tests.rs` (paused clock), one each in the grant, policy and tool tests.
  With the waits switched off, 8 of 10 selected device tests and 7 of 9 screen tests fail.
- `cargo test` for host-device, host-ports and host-skills passes. host-screen has one failure that is also on the baseline
  (`resolve_thread_upload_roots_allows_workspace_scratch_and_downloads_and_blocks_personal_and_sibling`).
- Two tests failed once in the full parallel run and passed alone: `routes_mock_change_abort_and_hold_requests_of_a_real_page` (host-screen)
  and `force_stop_answers_when_the_engine_never_stops` (host-mcp-dispatch).
- Clippy with `-D warnings` on the five crates and `cargo fmt --check` pass.
- NOT RUN: a real phone with a flickering cable.

## Review

- Plan audit (claude-opus-5-6, high): near-pass. It found the read-only bind after a flicker, the undocumented code and the bind
  without an id. All three are fixed.

## Open

- `screen.phone({ host })` checks the phone's class on the owning machine before the bind. A phone missing from that machine's list
  at that moment is still refused there.
