# Phone Use: per-device curtain epoch, tailnet pairing, and driver hardening

## Goal
A curtain on one phone never throws away a healthy picture of another phone. A physical iPhone can be used at a verified tailnet address, and a dropped connection never replaces its pairing key. A pause stops an Android gesture that is already running. Refusals and health reports say what is wrong.

## Baseline & Audit Evidence
Base `9c54699583` (includes #7295). Class C4: privacy curtain, pairing keys and input guards. Specification: `docs/prd/2026-12-25-roadmap/P0.md` (P0-03, P0-04) and `P1.md` (P1-07).

Read in code at that commit:
- E1. `crates/goat2-phone/src/guards/policy.rs`: one `security_epoch` for every device. Callers compare whole snapshots, so a transition on device B refuses a frame of device A.
- E2. `crates/goat2-host-device/src/physical_ios/protocol.rs` `validate_lan_wifi_host` and its twin in `bridge_script.py` refuse all of `100.64.0.0/10`.
- E3. `bridge_script.py` `pair_wifi` always opens lockdown and RemotePairing with `autopair=True`. In the pinned library a lockdown session that ends early while TLS starts is reported as "not paired", so it pairs again. A rejected RemotePairing key is replaced in place by a plain file write.
- E4. In the pinned library, `connect(autopair=False)` on the USB RemotePairing service returns normally when the phone rejects the key. The only positive sign of success is the session cipher.
- E5. The Android bridge checks for a pause before a gesture only. `GestureResultCallback` ends up to 3 s later. Its README lists this as a known limit.
- E6. Platform source (Android 10, 14, 15 `MotionEventInjector`): a gesture that continues a stroke the injector does not know is refused, and every pending injected event is cancelled with `ACTION_CANCEL`. No touch is injected.
- E7. `ProtectedAppsConfig` has no caller outside tests: every production adapter is built with `protected_apps: None`.
- E8. `cover.rs`: one element without a role or bounds makes the whole tree unreadable. A non-secure wrapper that covers most of a cell counts as an occluder, so the tap moves to the strip of the cell outside the picker.

## Plan
### 1. Per-device epoch (P0-03)
`CurtainSnapshot {active, global_epoch, device_epoch}`. The gate keeps `device_epochs: BTreeMap<curtain_key, u64>`, changed only under the transition lock. Global curtain transitions raise the global epoch. Observation curtains and holds (raise, clear, drop) raise the epoch of their device only. Entries are never removed, because a removed entry would restart at 0 and hide a raise and clear. `pixel_epoch` in `native_backend.rs` carries both numbers.
Tests: B's observation curtain, hold and hold drop leave A's snapshot equal. A's own raise and clear changes it (ABA). A global raise and clear changes both. Device ids in another letter case name the same device. An adapter observation of A survives a transition of B that happens during the read.

### 2. Tailnet address gate and pairing records (P0-04)
Rust:
- `validate_lan_wifi_host` stays as it is and stays the default for every caller.
- New `VerifiedWifiHost` with private fields, made by `VerifiedWifiHost::lan(host)` or `VerifiedWifiHost::tailnet(host, route)`. The second takes a canonical IPv4 address in `100.64.0.0/10`, refuses the service addresses `100.100.100.100` and `100.115.92.0/23`, and needs a route whose source address on this machine is in `100.64.0.0/10` too (UDP connect, no packet is sent) and is not the host itself.
- `POST pair-wifi` takes `allowTailnet: true`. Without it the answer is `remote_vpn_blocked` as today. With it the caller must be the person (`InputSource::Operator`), whichever backend runs.
- Trait method `pair_verified_wifi(&VerifiedWifiHost)`: the default serves LAN hosts through `pair_wifi` and refuses tailnet hosts. Both real backends implement it. The address is kept only when the backend answered `paired` for this UDID at exactly this address. The native daemon already has to name the verified UDID (`parse_pair_wifi`).
- Requests to the Python bridge carry `x-goat-wifi-host-scope: tailnet` next to a stored tailnet host. Only the host that verified it can send it (bearer token).
Python:
- `validate_wifi_host(host, allow_tailnet=False)` with the same ranges. `_ensure_rsd` accepts a tailnet host only when it is the one recorded for this UDID.
- Bonjour does not cross a tailnet, so the port comes from the last discovery of this UDID on the LAN. The tunnel to the tailnet address opens with `autopair=False`, and its pair-verify proves that the phone there holds our record. Without a known port: `wifi_unavailable`.
- `pair_wifi`: lockdown opens with `autopair=False` over USB and must name the same UDID. Trust is requested only after two separate connections in a row said "not paired". A timeout or a lost connection is an error and requests nothing.
- RemotePairing opens with `autopair=False`. Verified: the record is left alone. Rejected explicitly, or no record: pair into a staged file next to the record, open a new connection that verifies the staged key against the same phone, then `os.replace` onto the record. Any other end, cancellation included, deletes the staged file and leaves the old record byte for byte.
- A tailnet address is stored only after a tunnel to it was verified.
Tests (Python unit tests, Rust unit and route tests): timeout, EOF and cancel at each step keep the record bytes. An explicit rejection replaces it once, after verification. A failed verification of the staged key keeps the old record. Every range, flag and operator case.

### 3. Android bridge (P1-07)
- `ControlSnapshot.pauseEpoch` grows with each pause or revoke and never otherwise. The dispatcher hands the port a fence for the epoch it started with. `DeviceControlAccessibilityService` registers with the control state while a gesture runs. When the epoch moved, it cancels the gesture as in E6. It checks again right after `dispatchGesture`, so a pause between the check and the dispatch is not lost. A resume does not revive the gesture. The answer is `gesture_failed` (the phone may have acted, not retryable), so the host asks for a new observation.
- Health and `service_state` say why a service is away. `accessibilityDisconnectReason`: `turned_off`, `service_unbound`, `service_destroyed`, `not_connected_yet`. `notificationDisconnectReason`: `notification_access_off` or `notification_listener_unbound`. New error `notification_listener_unbound` (retryable) when access is granted but Android has not bound the listener. The host parses both, logs a change once and shows the code in the refusal.

### 4. OpenUrl on a companion phone
New read operation `resolve_url {url}` returns the package that opens a web address, or `app_not_found` when Android would ask the person. `open_app` gets the optional `url` the phone already accepts. `AndroidBridgeDriver::resolve_url_handler` fails closed (an older companion app answers `unknown_op`). `OpenUrl` resolves again, refuses a protected handler and opens the URL in exactly that package.

### 5. Protected apps in settings
- Contracts: `PhoneProtectedApps {added, excluded}` in `DeviceSettings` and as an optional field of `DeviceSettingsRequest::Configure` (replaces the whole choice). Generated TypeScript and schema follow. `packages/contracts` device state gets the optional field.
- The device service validates the choice before it saves it: an invalid identifier, an exclusion of an app that is always protected, an app on both lists or a list over the cap refuses the request with `invalid_input`, and nothing is saved. A silent drop would leave a person thinking an app is protected.
- The saved choice reaches every guard through `PhoneGuardToggles`, live. The sink takes the whole `DeviceSettings`. `DenylistPolicyGuard` reads it: added apps are always denied, exclusions count only for apps that are not in the immutable floor.
- The native iPhone helper has its own list and takes no exceptions. When blocking is on and a default app is excluded, the helper starts with `--allow-sensitive-apps` and the host guard enforces the rest of the list, as it already does for added apps.
- `SETTINGS_ACCESS.protectedPhoneApps` is `person`, an extra key outside every settings patch, like `memoryExternalSources`. No new tool.

### 6. Swipe start (goat2-phone, one call site in goat2-host-screen)
`Goat2PhoneAdapter::agent_swipe` is used by `screen.phone()` only. A swipe of a person is never changed. A flick with `edge: none` whose start lies in the outer 20% of the axis it travels moves its start along its own line to the inner edge of the band. It stays as asked when the screen size is unknown, a point lies outside the screen, less than half of the way would remain, or the element under the new start differs in a way that matters (a slider or switch). The new path is part of the asked path, so no screening result changes. The duration shrinks with the way, so the speed stays. The receipt names `startShifted {from, to, reason}` and `swipeStartedOn {ref, role, kind}` with `kind` keyboard, control or content, from the last observation. No text from the screen is copied.

### 7. Picker wrappers in cover.rs
Roles `PHPicker*`, `PXG*` hosts and `MTKView` that carry an explicit `isSecure: false` on a screen without any secure or password finding: (a) without bounds they are left out and no longer make the tree unreadable, (b) they are never a partial occluder, so a cell is tapped at its centre inside the picker. Every secure element still wins, and a wrapper without the explicit flag is treated as before.

## Plan audit
Independent audit (Opus 5.6, high) of the plan above: GO-WITH-FIXES, 0 P0, 7 P1, 9 P2, 3 P3. These points replace what the plan says above.

- **A1, section 2 (which phone answers).** Pair-verify in the pinned library is one-way, so it does not identify the phone. The gate now needs an online iOS device with exactly this address in the tailnet's own status (`goat2-fleet` reads it), checked at pairing and again, at most 30 s old, before each request of the Python bridge. The tunnel must report the same UDID. The native helper must answer `verifiedUdid`. An echoed `udid` or `deviceId` is not enough for a tailnet host. The route check is dropped.
  Deviation: the audit also asked for an address in the helper's answer. The helper has none (`{verifiedUdid, osVersion}`), so an address counts only when it is there, and must then match.
- **A2, section 2 (temporary refusals).** Only `AUTHENTICATION` or `UNKNOWN_PEER` in the second pair-verify reply counts as rejected. A key the phone accepted is kept as a pending file until it was verified or rejected, and is tried first the next time.
- **A3, section 2 (lockdown).** Trust is requested only when this machine has no record or the phone rejected the host id. A session that ends early while a record exists is an error. The person can ask again with `renewTrust: true`.
- **A4, section 2 (port).** The verified port goes back to Rust and is sent with the host header, so it survives a stop of the bridge.
- **A5, section 5 (helper flag).** Dropped. The helper keeps its whole list while blocking is on, so an exclusion does not open an app on helper-driven devices. Agent pictures now check the app in front before and after the capture when the person protects apps.
- **A6, section 5 (all guards).** `PhysicalIosService` and the Python bridge follow the same live list.
- **A7, section 7 (picker).** The wrapper is ignored as an occluder only when it covers at least half of the target and the target is smaller than the wrapper.
- **P2/P3 taken over:** one `Copy + Eq` epoch pair for every comparison. Wrapper filtering keeps list positions. The asked swipe path is screened first, and the start moves only within the same element, scroll container or row list. USB is forced for pairing. One deadline covers the whole pairing. The staged file does not match `remote_*`. `enabled: false` forgets a tailnet host. `notification_listener_unbound` is a known refusal. A cancelled gesture is explicitly not retryable. `resolve_url` names no protected app. The gesture fence is told before other listeners.
- **Known and left:** over the socket route `goat2-host-core` turns every configure error into `not_available`. That crate may not change here, so the reason is visible over HTTP only.

## Limits kept
`crates/goat2-host-core/src` is not touched. No ratchet is raised. `input.rs` (992 lines), `types.rs` (968) stay below 1000 lines, new code goes to new files.

## Build
What was built differs from the plan in these points:
- Section 2: a tailnet address travels to the Python bridge as `x-goat-wifi-host` with `x-goat-tailnet-port`. The port marks it as a tailnet address, so there is no separate scope header. A request without the pair makes the bridge forget the address and close its tunnel. Requests that only end something (release, stop stream, close tunnel) work while the phone is offline.
- Section 2: the tailnet's IPv6 block (`fd7a:115c:a1e0::/48`) lies inside the private range that LAN hosts may use. It was accepted as a LAN address before and is now refused.
- Section 2: a RemotePairing record is written with mode 0600.
- Section 5: `protectedApps` is reachable through the device configure request (HTTP and socket). There is no page for it in the app yet.

## Check
Regression tests that failed on the base code before the fix: curtain isolation and picker handling (`goat2-phone`), and the pairing tests in `test_bridge_script_pairing.py` run against the base script (13 failed assertions in 5 selected tests, among them the lost connection that replaced a valid key).
The pairing check also ran on the real pinned library class with a scripted phone: only codes 2 and 4 in the second reply count as a rejection.

## Code review
Round 1, independent (Opus 5.6, high), on `3666c6bf49`: GO-WITH-FIXES, 0 P0, 2 P1, 4 P2, 6 P3.

Fixed:
- **P1, protected app beside another app.** With two apps on an iPhone screen the bridge reported none, and an app the person added was then shown to agents. The bridge now reports every app it saw. Agents are refused when any of them is protected, and with `foreground_unknown` when none could be named while there are apps to stay out of.
- **P1, Android screenshots.** The agent screenshot tool did not check which app an Android phone or emulator on adb showed. It now checks every visible window before and after the picture. The person's own route is not checked.
- **P2, native helper.** It has no command to forget an address and can not ask the tailnet again, so it now refuses tailnet addresses.
- **P2, picker.** Only picker cells and images are tapped through a picker, and only when the picker says it is not secure.
- **P2, sideways swipes.** The start moves only in an area that shows it scrolls sideways, and never on a list row.
- **P3.** Requests that end control do not wait for the tailnet. A tailnet that did not answer is asked again. A tailnet address can be turned off while the phone is paused or a pairing runs. An action that was sent is reported as sent when the screen after it is withheld. A refused configure request saves nothing. A new pairing key is written whole or not at all.

Left open:
- Renewing trust and allowing a tailnet address are HTTP options without a control in the app. On the Python bridge, an iPhone that dropped its trust in a way that ends TLS early needs `renewTrust: true`. Before this change the app paired again by itself there.
- **Tailnet pairing works on the Python bridge only.** The native helper, the default on Unix, refuses it until it has a command to drop an address.
- **On the Python bridge, any protected app or blocking of sensitive apps now keeps agents off the iPhone entirely.** The pinned library does not name the app in front. Before this change input went through there, and the block did nothing. Naming the app needs another source, which has to be proven on a phone. This is a decision for the owner.
- The list of visible windows comes from `dumpsys window visible`. If a phone answers it in another form, agents get no screenshot while there are protected apps.
- Hosts older than this change read `notification_listener_unbound` as a refusal that may have acted.
- iOS simulators do not name the app in front, so the agent screenshot tool does not check them.

Round 2 on `94438808ec`: GO-WITH-FIXES, 0 P0, 1 P1, 1 P2, 4 P3. Both P1 of round 1 are closed. The new P1: the pinned library never names an app, so agents on the Python bridge were refused on every screen without a reason they could use. The refusal stays, because nothing else is proven to name the app. Its message and hint now say why, a test uses the shape of the library's elements, and the limit is listed above. The P2 and the P3 are fixed: tailnet pairing is refused on the native helper, turning an address off counts per device and also ends a tunnel of an abandoned pairing, the Android check also reads window owners and refuses a list without the app in focus, and an action that was sent is reported as sent whatever the next observation says.

Closing confirmation on `515425949c`: GO, 0 P0, 0 P1. Four P3 stay open for a follow-up:
- A failed wait for a settled screen after an agent's action still hides that the action was sent.
- The `foreground_unknown` hint says not to retry, also for a phone that is only between two apps.
- Turning a tailnet address off while an abandoned pairing still opens its tunnel leaves that tunnel until the next request or the idle cleanup.
- The settings text for blocking sensitive apps does not say that agents lose the whole iPhone on the Python bridge.

## Final checks
On `58f2e7a1db`, with this section and the wording of one contract comment as the only later changes (generated files checked again):
- `cargo clippy --all-targets -- -D warnings` for `goat2-contracts`, `goat2-phone`, `goat2-host-device`, `goat2-host-screen` and `goat2-host-mcp-dispatch`: clean. A first run with two jobs was killed for lack of memory, the passing run used one.
- `goat2-host-device` 514 tests passed.
- `check:ratchets` passed, no cap changed. `rust-production-unwrap-expect` 1610 of 1610, `host-core-src-lines` 87196 of 88000.

On `515425949c`, before the last change to `actions_android.rs` and this file:
- `goat2-contracts` 1045, `goat2-phone` 365, `goat2-host-screen` and `goat2-host-mcp-dispatch` 746 and 1141 tests passed.
- Surface parity, client parity, discipline and layer checks: 0 findings. Format: clean.
- Python bridge tests: 17 for pairing and guards, 35 for streams.

On `3666c6bf49`: Android bridge 124 tests passed. `apps/android-bridge` did not change after it.

NOT RUN:
- Anything on a physical iPhone, an Android phone or a real tailnet. `dumpsys window visible` was not seen from a real phone.
- The TypeScript test of `settingsAccess.test.ts`: the pinned Node.js 26.12.1 is not on this machine. The type check of `packages/contracts` reports one error, in `voiceWav.test.ts`, which this branch does not change.
- CI.
