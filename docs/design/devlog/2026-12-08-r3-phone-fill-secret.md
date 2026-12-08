# R3 Device Use: phone.fillSecret with host secret refs

## Goal
`phone.fillSecret(secretRef, mode?)` in `screen.phone()` types a credential the person saved through a
secure-input request (the same one-use `secret-ref:...` that `tab.fillSecret` takes) into an unlocked
phone's secure field, resolved on the host, so the model never sees the value. Every refusal is
fail-closed with nothing sent, and a call refused before the value is resolved keeps the one-use ref.
This slice lands the host side behind a switch that is off by default; see the open items below.

## Baseline & Audit Evidence
Baseline `origin/goat2` at `806ad517298` (2026-12-08). Sources: inferred from reading code at that commit.

- JS, engine and adapter already carry `phone.fillSecret(handle, mode?)`:
  `crates/goat2-host-screen/src/screen/phone_engine.rs:513` -> `Goat2PhoneAdapter::act` ->
  `CommandEngine::execute_one` (`crates/goat2-phone/src/engine.rs:1288`), which pins the snapshot,
  requires a secure field or lock keypad, holds the privacy curtain, resolves the handle through the
  engine's `SecretProvider` and hands `SecretValue` to `PhoneDriver::fill_secret`.
- Production builds the engine with no secret provider (`Goat2PhoneEngine::for_host` ->
  `Goat2PhoneAdapter::for_host`, `crates/goat2-host/src/server.rs:542`), so a host fill answers
  `secret_provider_unavailable`; only tests use `InMemorySecretProvider`.
- The host secret store the tab path uses (`SecretRequests`, `crates/goat2-host-secrets/src/requests.rs`)
  is never reached from the phone path; its crate doc says "phone surfaces are not wired to this module yet".
- `tab.fillSecret` gets `SecretRequests` per cell from the supervisor, already gated by
  `SecretVaultPolicy` (`crates/goat2-host-screen/src/screen/supervisor.rs:2019`); direct CLI REPL runs
  refuse `phone_fill_secret` at dispatch (`crates/goat2-host-screen/src/screen/child.rs:1171`).
- Devices without an in-process driver go to the `agent-iphone` sidecar, whose `act` wire carries only
  the handle (`crates/goat2-phone/src/sidecar.rs:433`); the sidecar cannot resolve a host ref, and the
  native daemon has no UDS live input (`2026-12-07-physical-ios-native-default-on.md`).
- Only `MockPhoneDriver` implements `PhoneDriver::fill_secret`; the trait default is `Unimplemented`.

## Decisions
- Alias = host secret ref. A handle starting `secret-ref:` is resolved from `SecretRequests`; any other
  handle keeps the existing engine-provider path unchanged (device aliases such as the lock-screen passcode).
- Lazy resolution. The host builds a one-call `SecretProvider` (`HostSecretRefProvider`) and passes it with
  the command (`Goat2PhoneAdapter::act_with_secret_provider` -> `CommandEngine::execute_one_with_secret_provider`).
  The engine asks it only after every fence passed (curtain, emergency stop, control epoch, taint, wait-auth,
  policy, snapshot pin, target check), so a call refused before resolution leaves the ref usable.
- Re-check after resolution (`fill_fences_still_hold`): emergency stop, live epoch (pause/revoke/expiry),
  taint, wait-auth, and the latest observation still being the one checked; otherwise nothing is sent.
- Driver error text never leaves the engine for a secret fill: only its code (`error_code_for`).
- One use, the thread's project, plain refs only: `SecretRequests::consume_for_device_if` reads under the
  consume lock with the thread's ledger scope, refuses website-bound, login and card refs, validates the value
  (1..=8192 chars, no control characters) before removal, then removes it once.
- Host-held target: explicit `locked: false`, a secure field, a known foreground bundle that is not on the
  browser list, and a driver advertising `supports_zero_touch_secret`. Otherwise `device_locked`,
  `no_secure_target_detected`, `secret_destination_refused` or `secret_fill_unsupported`, unsent.
- Sidecar devices refuse `secret_fill_unsupported` in the adapter before anything resolves.
- **Switch, default off** (`Goat2PhoneEngine::with_host_secret_fill`; production `for_host` leaves it off):
  host refs refuse `secret_fill_unsupported` unsent until the remaining pieces land. The agent guides
  (catalog phone topic, phone skill) do not advertise host refs while it is off.

## Plan audit (Terra xhigh, REVISE) and code review round 1 (Terra xhigh, REVISE)
Addressed in code: driver error scrub; post-resolution re-check; capability gate; unknown foreground and known
browsers refused; refusals before resolution keep the ref (tests on the real store).
Open, and the reason the switch stays off (the last pieces before turning it on):
- No production delivery: only `MockPhoneDriver` implements `PhoneDriver::fill_secret`; the `agent-iphone`
  `act` wire carries a handle only and the native daemon has no UDS live input. Needs an upstream wire that
  takes a host-resolved value with an atomic focused-secure-field and snapshot/epoch check at delivery.
- Destination: a cached observation is not a live focus guarantee, and the browser list fails open (unlisted
  browsers, embedded web views). Needs a ref bound to the app it is for (a secret request field naming the
  bundle; a contract change) or a person-approved bundle allowlist, failing closed otherwise.
- One use after resolution (P2, fix forward): a refusal after the value left the store (re-check failed,
  driver error) spends the ref, as the tab path does once it consumed. A reserve/commit store API would keep it.
- Post-delivery privacy (P2): the curtain hold ends when the driver returns; a driver post-fill secrecy
  contract (no echo in later observations or media) is part of the driver work above.

## Proofs (observed on this branch, Linux x86_64)
- `cargo test -p goat2-host-screen -p goat2-host-device -p goat2-host-mcp-catalog -p goat2-phone
  -p goat2-host-secrets -p goat2-host-skills --lib`: all pass on the final head (206/8/285/146/54/25, 0 failed).
- New tests: goat2-phone `host_held_*` (6), goat2-host-secrets `a_device_fill_*` (2), goat2-host-screen
  `phone_port::fill_secret_tests` (4 with the switch on: success with canary never in the cell frame and one recorded fill,
  one use, website ref refused and still usable on its site, malformed ref; locked phone keeps the ref;
  no store; switch off).
- Red/green by mutation (each restored): dropping the post-resolution re-check fails 2 tests; passing driver
  errors through fails 1; treating host-held targets like device aliases fails 1; ignoring the host-ref
  prefix in host-screen fails 2.
- `cargo check --workspace --tests`, `cargo clippy -p goat2-host-screen -p goat2-host-device -p goat2-phone
  -p goat2-host-secrets --tests --no-deps -- -D warnings`, `cargo fmt --all --check`, `pnpm check:ratchets`
  (prompt-budget 18846/18846), `node scripts/check-discipline.ts` (0 findings),
  `python3 scripts/check-layers.py --manifests`: pass.
- Reviews: plan audit REVISE and code review round 1 REVISE (findings above); round 2 PASS (switch off: no
  reachable production host-ref resolution or plaintext delivery; device-alias path unchanged).
- NOT RUN: a fill on a physical iPhone, simulator or Android device (no production driver path; this host is
  Linux with no device), macOS and Windows hosts (CI).
