# Slice 2 (C4): Mobile OAuth Sign-In -> Automatic Pen 2 Discovery & 1-Tap Join

## Classification & Objective

- **Work Class**: **C4** (Security, OAuth/PKCE, Keychain/Keystore secret handling, Pen 2 admission & E2EE `pen-account-room-v1`, cross-channel isolation, iOS/Android native bridge).
- **Baseline**: `06015191fa3` (`origin/goat2`, immediately after Slice 1 PR #4910).
- **Governing Security Rule (P3 reconciled with Slice 1)**: For Slice 2 Mobile OAuth, **every first-time phone Noise key admission ALWAYS requires explicit 1-click Desktop approval with matching 6-digit SAS + fingerprint (`LocalUiOnly`)**, even on unlocked meshes. Already-listed phones in `phones.json` connect directly with 1 tap as ordinary listed clients.

## Two-Phase Discovery Architecture (Resolves A-Gate R1 P0 #1)

1. **Phase 1 — Bootstrap Discovery (Fresh phone, zero paired machines, zero `roomKey`)**:
   - User taps **Sign in with Google** (or GitHub) on Mobile -> system browser (`ASWebAuthenticationSession` / Android Custom Tabs via `expo-web-browser` `openAuthSessionAsync`, NEVER WebView).
   - Mobile binds the sign-in flight to its Keychain-stored Pen phone identity (`signPriv`/`signPub`, `noisePriv`/`noisePub`) via `POST {loginUrl}/v1/device/start` (`StartMessage(signPub, noisePub, name)` proof), generates a 256-bit CSPRNG `state` nonce + PKCE `S256` (`code_verifier` 32B CSPRNG, `code_challenge = BASE64URL(SHA256(code_verifier))`), and opens the system browser.
   - After sign-in, Mobile verifies `login.Token` cryptographically in Go (`VerifyMobileLoginToken`, anchoring `tok.LoginKey` against `GET {loginUrl}/v1/keys` and calling `tok.Assertion.Check(..., now)` + `tok.Assertion.ForKeys(signPub, noisePub)`) before accepting or persisting anything.
   - `tok.Mesh.Members` provides the signed-in account's authenticated machine roster `(meshId, nodeId, noisePub, name)` without any secrets. Mobile combines those entries with the build's compiled channel-allowlisted relays (`pen/mobile.AllowedRelays()`) and renders **"Your machines"** immediately with honest status (`"Account machine · tap Connect"` — never claiming live online status before dialing), plus explicit offline / relay-exhaustion error states and always-available QR/link pairing fallback.
   - User taps **Connect** -> Mobile runs `RequestPhoneAccountAdmission` (Noise_IK `KindAccount` `0x04`, `Stream: "account-phone"`, racing channel-allowlisted relays, stripping `relayAllowed: false` entitlement) -> Desktop displays 1-click **Phone Account Approval** card with matching 6-digit SAS (`session.SAS(sec.HandshakeHash)`) + fingerprint -> User clicks **Allow** on Desktop -> Host executes the staged commit protocol below -> Mobile receives `admitted`, saves machine to `PenMachines` (with `accountId` + `meshId`), dials as an ordinary listed client (`KindSession` `0x01`), and fetches `{ accountId, meshId, epoch, roomKey, relayUrls, channel }` over that Noise_IK session (`GET /api/account/room-key`).
2. **Phase 2 — Live E2EE Presence & Auto-Discovery (Post-approval)**:
   - Mobile persists `{ accountId, meshId, epoch, roomKey }` in OS Keychain (`expo-secure-store`, `AFTER_FIRST_UNLOCK_THIS_DEVICE_ONLY`) and subscribes to `SubscribeChannelAccountRoom` (`/v1/account-room/<accountId>` using channel+epoch-derived `HKDF-SHA256(roomKey, salt=accountId, info="pen-account-room-channel-v1\x00"+state.Proto()+"\x00"+uint64BE(epoch))`).
   - All signed-in Desktop members of the mesh share the same `(epoch, revokedPhones, roomKey)` via authenticated member-to-member Noise_IK replication (`Stream: "account-room-key"`) and publish versioned, bounded E2EE presence (`PresenceMetaV1`) into the room.
   - Mobile validates every presence record against the **exact `(meshId, nodeId, noisePub)` in the authenticated roster** + `(channel, allowedRelays)` (never treating shared-room presence as authority by itself), merging live online badges onto roster machines.

## Authoritative Phone vs Machine Approval Isolation (Resolves A-Gate R1 P0 #2)

- **ZERO shared dispatch or ID namespace** with machine joins (`d.pending`, `account.approve`, `account.deny`, `ClientFrame::AccountJoinAnswer`, `mesh.AdmitAccount`, or `accountVerified`).
- **Separate daemon table & control ops** (`pen/internal/daemon/phone_account_admit.go`):
  - `d.phoneAdmits` holds pending phone-account admissions keyed by **full 128-bit CSPRNG `requestId`** (`"pa_" + 32 hex chars`), immutably bound to `{ requestId, noisePub, signPub, name, platform, email, accountId, meshId, loginUrl, bindingKid, channel, sas, fingerprint, createdAtMs, expiresAtMs }` (max 16 pending, 5-minute TTL, 5s per-key replace cooldown).
  - Dedicated local-only control ops: `phone.account.watch` (streams sanitized `PhoneAccountPendingView` with zero raw assertions/cards/JWTs), `phone.account.claim`, `phone.account.commit`, `phone.account.abort`, `phone.account.deny`.
  - `account.approve` / `account.deny` ONLY touch `d.pending` and reject any `pa_*` or phone request ID. `phone.account.*` NEVER calls `d.approve`, `mesh.AdmitAccount`, or `commitClient(accountVerified)`.
- **Separate Rust contract & local-UI-only HTTP routes**:
  - New `PhoneAccountApprovalRequest` struct (`requestId` matching `^pa_[0-9a-f]{32}$`, `sasCode` 6-digit, `fingerprint`, `name`, `platform`, `email?`, `requestedAt`, `expiresAt`) pushed on `HostFrame::HostStatus.phone_account_approvals` (and **stripped** for non-local/phone WS subscribers in `crates/goat2-host-ws/src/ws/feeds_status.rs`!).
  - Local-UI-only HTTP routes behind `ui_token` Bearer + `http_guard`: `GET /api/account/phone-pending`, `POST /api/account/phone-pending/approve`, `POST /api/account/phone-pending/deny` (NEVER mounted on `phone_account_router`).
  - **`crates/goat2-host-core/src` net lines = 0 (untouched).**

## Fail-Closed Staged Commit Protocol for Phone Approval (Resolves A-Gate R1 P1 #4 & R2 P1 #1)

Prevents any phone from opening a listed-client session before final generation-fenced commit, and ensures crash/race safety:

1. **Account-generation counter (`d.acctGen uint64`)**: Monotonically bumped under `d.acctSave` on every `accountLogout`, `DeleteAccountCascade`, `unbind`, `replaceMesh`, and `d.Stop()`.
2. **Staged admission fence (`d.stagedPhoneBlock map[string]struct{}`)**: Checked inside `admitClient` (`pen/internal/daemon/clients.go`) BEFORE admitting any `KindSession` `0x01` from a listed `noisePub`. If `noisePub` is in `d.stagedPhoneBlock`, `admitClient` refuses with `errNotAdmitted` (`4401`) even if `reg.clients` already lists `noisePub`!
3. **Serialized 3-step commit under `Phones.change` lock**:
   - **Step 1 (`phone.account.claim { requestId }`)**: Under `d.acctSave` + `d.phoneAdmitsMu`, Pen validates `requestId` is `waiting`, unexpired, `!isAccountDeleting()`, `!isSignedOutMarker()`, mesh binding `(accountId, loginUrl, kid, meshId)` unchanged, `noisePub` not revoked/member, `signPub` not denied. Transitions entry to `committing`, **adds `noisePub` to `d.stagedPhoneBlock`**, and returns `{ expectedAcctGen: d.acctGen, noisePub, name, platform, accountId, meshId }`.
   - **Step 2 (`Phones::stage_account_phone_sync`)**: Host checks `MAX_PHONES`, writes a durable `<data_dir>/mesh/phones.staged.json` journal entry (`{ requestId, deviceId, noisePub }`) BEFORE touching `phones.json`, writes `phones.json` atomically + bumps `phones.gen`, and **synchronously awaits `registration.clients(gen, pairs)` ACK from Pen**. (Because `d.stagedPhoneBlock[noisePub]` is active, the phone STILL cannot open any `KindSession` `0x01` during Step 2!) If save or `service.clients` ACK fails -> Host rolls back `phones.json` + removes `phones.staged.json`, calls `phone.account.abort(requestId)` (which clears `stagedPhoneBlock` and closes/aborts), and returns 503.
   - **Step 3 (`phone.account.commit { requestId, expectedAcctGen, deviceId, environmentId, label }`)**: Under `d.acctSave` + `d.phoneAdmitsMu`, Pen atomically re-verifies `d.acctGen == expectedAcctGen && !d.isAccountDeleting() && !d.isSignedOutMarker() && sameBinding`!
     - **Success**: Atomically deletes `noisePub` from `d.stagedPhoneBlock`, removes `requestId` from `d.phoneAdmits`, sends `{"t":"admitted","deviceId","environmentId","label"}` to the waiting phone over `KindAccount` and closes `CodeNormal`, and returns `{ committed: true }` to Host -> Host removes `<data_dir>/mesh/phones.staged.json`!
     - **Race / Abort (logout/delete/unbind occurred during Step 2)**: Pen returns `{ committed: false, aborted: true }` (keeping `noisePub` in `d.stagedPhoneBlock` until rollback finishes!), Host rolls back `deviceId` from `phones.json` + pushes reverted `service.clients` + removes `phones.staged.json` + calls `phone.account.abort(requestId)`!
   - **Crash / Ambiguous ACK recovery**: On `Phones::load(data_dir)` at host startup, if `<data_dir>/mesh/phones.staged.json` exists (meaning the host crashed before Step 3 finished cleanly), Host automatically purges the uncommitted `deviceId`/`noisePub` from `phones.json` before registering `service.clients` with Pen — guaranteeing a crashed/ambiguous approval NEVER leaves an uncommitted phone trusted!

## Mesh-Wide Revocation Authority & Room-Key Rotation (Resolves A-Gate R1 P1 #3 & R2 P1 #2)

- **State** (`pen/internal/daemon/account_room_key.go`): persisted `0600` as `<pen_dir>/account_room_key.json` (`accountId`, `meshId`, `epoch uint64 >= 1`, `createdBy nodeId`, `updatedAt`, `revokedPhones: map[noisePub]int64`) + `<pen_dir>/account_room.key` (32-byte key, `0600`), zeroed (`zeroSecretBytes`) on rotation, logout, unbind, deletion, and stop.
- **Mesh-wide revocation enforcement**:
  - Revoking a phone on Desktop A (`Phones::remove_phones` -> calls Pen `account.room.rotate { revokeNoisePubs: [noisePub...] }`) records `noisePub` in `RevokedPhones`, increments `Epoch = cur.Epoch + 1`, generates a fresh CSPRNG 32-byte `Key`, persists atomically, and pushes `(Epoch, RevokedPhones, Key)` over authenticated member-to-member Noise_IK (`KindSession` `0x01`, `Stream: "account-room-key"`) to all active non-revoked mesh members.
  - On **any** Desktop B serving `GET /api/account/room-key`, Pen checks `callerNoisePub` against `RevokedPhones`: if `callerNoisePub` is in `RevokedPhones` (even if Desktop B's local `phones.json` still lists it!), Pen refuses with `phone_revoked` (HTTP `403`), AND Desktop B's host also removes that phone locally on revocation sync (`account.room.revoked` check).
- **Partition-safe concurrent rotation convergence (zero regression to pre-revocation key)**:
  - On member-to-member sync (`mergeRoomKeyState(local, remote)`):
    1. Compute `union = local.RevokedPhones ∪ remote.RevokedPhones`.
    2. If `len(union) > len(local.RevokedPhones)` AND `len(union) > len(remote.RevokedPhones)` (partitioned concurrent revocations where NEITHER key was generated after all revocations!): **reject BOTH old keys**, mint a fresh CSPRNG 32-byte key at `Epoch = max(local.Epoch, remote.Epoch) + 1` with `RevokedPhones = union` and `CreatedBy = d.nodeID`, zero old keys, persist atomically, and push the merged epoch back to peers!
    3. If one side's `RevokedPhones` is a strict superset of the other's (`remote ⊃ local`): strictly adopt `remote` if `remote.Epoch >= local.Epoch`; if `remote.Epoch < local.Epoch` (stale-epoch superset), mint a fresh key at `max+1` with `union` so no pre-revocation key ever wins!
    4. Only when `local.RevokedPhones == remote.RevokedPhones`: higher `Epoch` wins; on equal `Epoch`, lexicographically smallest `CreatedBy` (`nodeId`) wins deterministically!
  - Member revocation (`len(v.Revoked)` increases on `viewChanged()`) also triggers `rotateRoomKey(nil)` automatically.
  - Channel + epoch key derivation (`DeriveChannelEpochRoomKey(baseKey, accountID, epoch)`): `HKDF-SHA256(baseKey, salt=accountID, info="pen-account-room-channel-v1\x00"+state.Proto()+"\x00"+uint64BE(epoch))` -> revoked phones/members on older epochs immediately have a different `roomTag` + AEAD key.

## Anchored `auth.trygoat.ai` Contract & OAuth Flow (Resolves A-Gate R1 P1 #5 & R2 P1 #3)

- **Verified checked-in `auth.trygoat.ai` endpoints** (`pen/internal/login/client.go`, `crates/goat2-host-ws/src/account_oauth_handoff.rs`):
  - `GET /v1/keys`: fetches current login service Ed25519 keys (`[]login.Key`) over HTTPS (loopback HTTP in tests only).
  - `POST /v1/device/start`: `{ signPub, noisePub, name, proof: Ed25519(StartMessage), provider }` -> `{ deviceCode, userCode, verificationUri, verificationUriComplete?, interval, expiresIn }`.
  - `GET /v1/oauth/{provider}/start?code={userCode}&callback={redirectUri}&state={state}&prompt=select_account` (opened in system browser `WebBrowser.openAuthSessionAsync`; PKCE `S256` `code_challenge` + `code_challenge_method=S256` are included ONLY when explicit direct-mobile-callback mode is enabled; default flow sends the exact verified handoff params + supports direct callback when `auth.trygoat.ai` redirects to `<variant.scheme>://oauth/callback?state=...&handoff=...` AND falls back cleanly to RFC 8628 device-code polling + manual handoff paste via `POST /v1/device/complete-handoff { deviceCode, handoffCode }`, without claiming unverified server PKCE exchange support!).
  - `POST /v1/device/token`: `{ deviceCode, proof: Ed25519(PollMessage) }` -> `200 Token` / `428 pending` / `429 slowDown` / `410 expired` / `403 denied` / `409 conflict`.
- **Anchored cryptographic verification (`VerifyMobileLoginToken`)**:
  1. Anchors `tok.LoginKey` against the trusted keyset fetched from `GET {loginUrl}/v1/keys` (verifying `Kid` AND exact `Pub` match; NEVER blindly trusting `tok.LoginKey` from the token response!).
  2. Calls `tok.Assertion.Check(login.Binding{ LoginURL: loginUrl, Key: trustedKey, Sub: tok.Account.Sub, AccountID: tok.Account.CanonicalAccountID(), Provider: provider }, now)` — enforcing signature verification, issuer, account binding, AND **current-time validity (`Iat <= now + Skew` and `Exp + Skew > now`)**!
  3. Verifies `tok.Assertion.ForKeys(phoneSignPub, phoneNoisePub)`!

## E2EE Wire Secrets vs Redaction Boundary (Resolves A-Gate R1 P1 #6)

- **Authorized E2EE-only secret carriers**:
  1. `login.Assertion` ONLY inside Noise_IK `KindAccount` (`account-phone`).
  2. 32-byte `roomKey` ONLY inside Noise_IK `KindSession` `0x01` (`GET /api/account/room-key`, owner-paired non-revoked phones, `Cache-Control: no-store`) and member-to-member Noise_IK `account-room-key`.
- **Strictly prohibited everywhere else**: zero OAuth `code`, `handoff`, PKCE `code_verifier`, `state`, Bearer/entitlement JWTs, assertions, or `roomKey` in plaintext transport, logs, UI error banners, diagnostics, `AccountStatus`, `HostStatus`, `phone.account.watch`, AsyncStorage, or SQLite.
- **Closed allowlisted error codes**: Go `pen/mobile/account_auth.go` NEVER forwards `HTTPError.Body` across Go/native/JS; maps all upstream/wire errors to closed fixed codes/messages, backed by `redactMobileAuthError()` in TS.

## Mandatory Roster-Matched Presence Decoder (Resolves A-Gate R1 P1 #7 & R2 P1 #5)

- Add `PublishPresenceWithMeta(nodeID, name string, online bool, relay, metaJSON string) error` (`len(metaJSON) <= 2048`, valid JSON object) to `pen/mobile/account_room.go`.
- `PresenceMetaV1`: `{ "v": 1, "channel": "dev"|"release", "meshId": string, "noisePub": string, "relays": string[] }`.
- Mobile decoder (`decodeAndFilterAccountRoomPresence`) enforces ALL of:
  1. `meta.v === 1`, valid JSON, `<= 2048` bytes, valid `nodeId` & 43-char canonical base64url `noisePub`, `meta.channel === compiledNativeChannel`, `meta.meshId === session.meshId`.
  2. **Mandatory exact authenticated roster match**: `authenticatedRoster.get(node.nodeId)` MUST exist AND `roster.meshId === meta.meshId` AND `roster.noisePub === meta.noisePub`! Unknown or mismatched `(meshId, nodeId, noisePub)` records are **dropped fail-closed** (never rendered, never dialed).
  3. Every relay filtered strictly through compiled `allowedRelays()`.

## Durable Fail-Closed Sign-Out & Account Mismatch Protection (Resolves A-Gate R1 P1 #8 & R2 P1 #4)

- `PenMachine` gets optional `accountId?: string` and `meshId?: string` (QR-paired machines have `accountId === undefined`, preserved untouched as `"unlinked_qr"`, never silently wiped or overwritten; machines with different `accountId` trigger explicit mismatch recovery UI).
- **Monotonic `sessionGen` fencing** on every async boundary (`signIn`, `signOut`, `subscribeRoom`, `requestAdmission`, `provisionRoomKey`, `persistSession`).
- **Two-store fail-closed sign-out invalidation (zero resurrection after process death)**:
  - Each signed-in session carries a unique random `sessionId` (UUID).
  - Non-secret durable invalidation store (`invalidatedSessionStore`: expo file / persisted record holding ONLY `{ invalidatedSessionIds: string[] }` — zero secrets!).
  - On `signOut()`:
    1. Immediately bump `sessionGen`, clear in-memory session, stop `AccountRoomSub` (Go `zeroBytes`), cancel in-flight admissions.
    2. **First**, durably persist `session.sessionId` into `invalidatedSessionStore`.
    3. Delete all SecureStore secret keys (`session`, `assertion`, `entitlement`, `roomKey`, `identity`).
    4. **Fail-closed semantics**:
       - If all SecureStore deletes succeed -> sign-out succeeds cleanly (keeping `sessionId` in `invalidatedSessionStore` or pruning once SecureStore confirms absence).
       - If a SecureStore delete fails BUT `invalidatedSessionStore` persisted `sessionId` -> on next startup, hydration checks `invalidatedSessionStore` FIRST, sees `stored.sessionId` is invalidated, **refuses to hydrate**, retries deleting all SecureStore keys, and surfaces retry status!
       - If **BOTH** SecureStore deletion AND `invalidatedSessionStore` write fail -> `signOut()` **rejects with `sign_out_failed` (NEVER reports sign-out complete!)**, keeping the UI in a locked sign-out-incomplete recovery state prompting retry/reinstall!

## Decisions & Audit Log

- **2026-12-10 (A-Gate R1 — `codex / gpt-6.1-terra / xhigh`, fallback from `xai/grok-4.7` HTTP 402)**: Flagged 2 P0s + 6 P1s + P2/P3.
- **2026-12-10 (A-Gate R2 — `codex / gpt-6.1-terra / xhigh`, `continueFrom`)**: Confirmed P0 #1 & P0 #2 resolved; flagged 5 remaining P1s (staged pre-commit client admission race; mesh-wide phone revocation & concurrent offline room-key rotation; `auth.trygoat.ai` PKCE gating + anchored `/v1/keys` & time validity check; durable fail-closed sign-out invalidation against process death; mandatory exact `(meshId, nodeId, noisePub)` roster match in presence decoder). All 5 resolved above for Round 3.
- **2026-12-10 (A-Gate R3 — `codex / gpt-6.1-terra / xhigh`, `continueFrom`; 3-round A-Gate cap reached, 3 final P1 hardening specs incorporated into Phase B)**:
  1. **Durable Pen-side staged fence (`phone_staged_block.json`, `0600`)**: Pen persists `stagedPhoneBlock` to disk in `<pen_dir>/phone_staged_block.json` and reloads it at daemon startup BEFORE `acceptLoop` starts, so an independent Pen crash/restart during Step 2 never drops the fence; Host retains `phones.staged.json` and Pen retains `phone_staged_block.json` until rollback is both durably saved AND ACKed by `service.clients`.
  2. **Member + phone revocation vector & partition-time freshness check**: `AccountRoomKeyState` carries both `RevokedPhones` and `RevokedMembers` (snapshotted from `v.Revoked`); merging divergent phone OR member revocation sets forces a fresh key at `max(epoch)+1` with the union. On multi-member meshes (`len(v.Members) > 1`), `account.room.key` fails closed (`revocation_sync_required`) if no peer sync succeeded within the freshness window (2m) and an immediate sync fails to reach peers.
  3. **Fail-closed startup invalidation gate & explicit OS-storage boundary**: Startup refuses to hydrate any SecureStore session if reading `invalidatedSessionStore` fails or is corrupt; if BOTH `invalidatedSessionStore` write and SecureStore delete fail simultaneously (unwritable OS storage), `signOut()` returns `sign_out_failed` (never falsely claiming sign-out completed), and this physical OS-storage boundary is documented honestly rather than claiming impossible durability when every OS store refuses writes.

## Phase B Implementation Summary

- **Layer 1 (Go Pen Daemon, Shared Account Room, Mobile Core & Native Bridge)**:
  - `pen/internal/accountroom/publisher.go`: Single source of truth for `DeriveChannelEpochRoomKey` (HKDF-SHA256 bound to `state.Proto()` + `epoch`) and desktop E2EE presence `Publisher` (zeroes secrets on `Stop()`, breaks any `daemon -> mobile` import cycle).
  - `pen/internal/pathrace/pathrace.go`: Added `account-phone` and `account-room-key` to `ControlStream`.
  - `pen/mobile/account_room.go` & `pen/mobile/account_auth.go`: Added `SubscribeChannelAccountRoom`, `PublishPresenceWithMeta` (`<= 2048 B`), `NormalizePenDeviceName`, `SignDeviceStartProof`, `SignDevicePollProof`, `VerifyLoginToken` (anchors `tok.LoginKey` against `/v1/keys` + `Check` validity window + `ForKeys`), and `RequestPhoneAccountAdmission` (Noise_IK `KindAccount` `0x04` `account-phone` + local handshake-hash SAS verification).
  - `pen/internal/daemon/phone_account_admit.go` & `pen/internal/daemon/account_room_key.go`: Implemented `phoneAdmitBook` (128-bit `pa_<32hex>` requestId, durable `phone_staged_block.json` fence surviving independent Pen restarts, `phone.account.{pending,watch,claim,commit,abort,deny}`, `account.approve`/`deny` reject `pa_*`) and partition-safe `AccountRoomKeyState` (`RevokedPhones` + `RevokedMembers`, `max(epoch)+1` fresh key on divergent histories, 2m freshness guard `ErrRevocationSyncRequired`).
  - `apps/mobile/modules/goat-pen/{go/account_room.go,go/account_auth.go,ios/GoatPenModule.swift,android/.../GoatPenModule.kt,accountAuth.ts,index.ts}`: Exposed native bridge methods and event listeners.
- **Layer 2 (Rust Contracts, Host Mesh/WS & Desktop UI)**:
  - `crates/goat2-contracts/src/{account_join.rs,subscribe/host_frame_status.rs}` + regenerated `packages/contracts-rs/`: Added `PhoneAccountApprovalRequest`, `valid_phone_request_id`, and `HostFrame::HostStatus.phone_account_approvals` (local UI only, stripped on phone/remote WS subscribers).
  - `crates/goat2-host-mesh/src/{phones.rs,account_join.rs}`: Added `phones.staged.json` crash-recovery purge in `Phones::load`, `stage_account_phone_sync`, `finalize_staged_account_phone`, `rollback_staged_account_phone`, `account.room.rotate` on phone removal, `watch_phones` (`phone.account.watch`), and `pa_*` guard in `AccountJoins::answer`.
  - `crates/goat2-host-ws/src/{account_pending_http.rs,account_manage_http.rs,account_http.rs,ws/phone.rs,ws/feeds_status.rs}`: Mounted local-UI-only `/api/account/phone-pending{,/approve,/deny}` with 3-step fail-closed staged commit & rollback, and owner-phone-only `GET /api/account/room-key` (`Cache-Control: no-store`, `403 phone_revoked`, `503 revocation_sync_required`).
  - `crates/goat2-host-core/src/core/commands.rs`: `+2/-2` lines (`0` net lines).
  - `apps/web/src/{auth/cloudAccountApi.ts,auth/cloudAccountClient.ts,onboarding/AccountJoinDock.tsx}`: Desktop dock renders `phoneAccountApprovals` and routes exclusively to `/api/account/phone-pending/{approve,deny}` (never `account_join_answer`).
- **Layer 3 (Mobile OAuth, OS Keychain/Keystore, Discovery Controller, UI & 9 Locales)**:
  - `apps/mobile/src/connection/penMachines.ts`: Added optional `accountId?` and `meshId?` (QR-paired machines stay unlinked).
  - `apps/mobile/src/lib/appLinking.ts`: Filtered `://oauth/callback` out of navigation deep-link handler.
  - `apps/mobile/src/features/cloud/{mobileOAuthSecureStore.ts,mobileOAuth.ts,mobileAccountDiscoveryCodec.ts,mobileAccountDiscovery.ts,mobileAccountDiscoveryInstance.ts,MobileAccountDiscoverySection.tsx}`: Implemented system-browser OAuth (`ASWebAuthenticationSession` / Custom Tabs + PKCE S256 + constant-time `state` + variant-pinned callback scheme), Keychain/Keystore-only storage with fail-closed startup invalidation gate, Phase 1 bootstrap roster + Phase 2 E2EE room discovery with mandatory `(meshId, nodeId, noisePub)` roster matching, 1-tap connect with 6-digit SAS waiting card, account mismatch preservation banner, and generation-fenced atomic sign-out.
  - Mounted `<MobileAccountDiscoverySection />` on `ConnectionsNewRouteScreen.tsx` (extracted `connectionsNewHelpers.ts` to keep 965 lines < 1000 ratchet), `ConnectionsRouteScreen.tsx`, and `SettingsAccountRouteScreen.tsx`; updated all 9 mobile translation catalogs (`de`, `en`, `es`, `fr`, `ja`, `ko`, `pt-BR`, `ru`, `zh`).

## C4 C-Gate Round 1 -> Round 2 Fixes (`thr_1243b9e071102b3379a52f59a965f168`)

All 9 P1 findings from C-Gate Round 1 (`codex / gpt-6.1-terra / xhigh`) were fixed and verified:
1. **Unsigned `tok.Mesh` roster**: Flagged `rosterUnverified: true` in `pen/mobile/account_auth.go` (bootstrap hints only, always gated by interactive 6-digit SAS + 1-click Desktop approval). Added desktop-authenticated `members` from `d.view().SortedMembers()` to `AccountRoomKeyProvision` -> `GET /api/account/room-key` -> `MobileAccountRoomKeyRecord.verifiedMembers`; `decodeAndFilterAccountRoomPresence` validates E2EE presence exclusively against `verifiedMembers`.
2. **Durable revocation rotation**: `Phones::remove` now writes `phones.room-revocations.json` before calling Pen, synchronously awaits `account.room.rotate` when Pen is attached, and replays pending rotations on `resend_later()` / `attach()`.
3. **3+ member partition freshness**: Replaced scalar `lastSyncAt` with per-peer `peerSyncAt map[string]time.Time` and `allPeersFreshLocked(v, d.nodeID, now)` requiring every active peer to be within `roomKeyFreshnessWindow` (tested in `TestAccountRoomKeyThreeMemberPartialSyncFailsClosedAndSingleAtomicFile`).
4. **Single atomic room-key transaction**: Consolidated `account_room.key` + `account_room_key.json` into one atomic `0600` `account_room_state.json` and rolled back in-memory state on any `saveLocked()` error.
5. **Sign-out vs commit race**: Tracked `inFlightCommit` in `mobileAccountDiscovery.ts`; `signOut()` awaits `inFlightCommit` before `clearSession()`, and `onAdmitted` invokes `rollbackAdmittedMachine` if sign-out races mid-commit.
6. **Fail-closed native channel check**: `verifyNativeChannel()` now fails closed (`phase: "channel_mismatch"`) on `null` or error from `penChannel()`.
7. **Sign-out per-node key cleanup**: Added `cleanupSignedOutAccountKeys(accountId)` deleting `goat.pen.key.<nodeId>` strictly for `m.accountId === accountId` while preserving QR-paired (`accountId === undefined`) and other-account machines untouched.
8. **Admission event race**: Registered `addPhoneAdmissionListener` BEFORE invoking `requestPhoneAccountAdmission`, with early-event buffering and replay in both `apps/mobile/modules/goat-pen/accountAuth.ts` and `mobileAccountDiscovery.ts`.
9. **Already-paired discovery & room-key upgrade**: Added 1-tap `Open` action on already-paired rows and automatic `/api/account/room-key` probe of already-paired hosts in `startAccountRoomIfProvisioned`.

### C-Gate Round 2 (same reviewer `thr_1243b9e071102b3379a52f59a965f168`) — 6 surgical P1 refinements resolved

1. **Unverified bootstrap roster UX (#1)**: Propagated `rosterUnverified` end-to-end (`mobileOAuth.ts` -> `MobileAccountDiscoveryState.rosterUnverified` -> `MobileAccountDiscoverySection.tsx`) with an explicit unverified-hint notice and SAS-bound CTA (`Request approval`) before any desktop-authenticated `verifiedMembers` roster is obtained.
2. **Revocation journal durability before mutation (#2)**: Reordered `Phones::remove` in `crates/goat2-host-mesh/src/phones.rs` to durably persist `phones.room-revocations.json` BEFORE sending the updated `service.clients` list or saving `phones.json`; changed `read_pending_room_revocations()` to return `Result<BTreeSet<String>, String>` so I/O/corruption errors fail closed (`NotRevokedAtNode`) instead of silently masquerading as an empty journal.
3. **Fail-closed member revocation & persistence rollback (#4)**: Updated `ensureRoomKeyMemberRevocations()` in `pen/internal/daemon/account_room_key.go` to return `error` and propagate RNG/save failures out of `AccountRoomKeyForPhone()` and `SyncAccountRoomKey()`; added full in-memory state rollback on `saveLocked()` failure in `RotateAccountRoomKey()` and epoch-1 initialization so stale keys are never published or served after known revocation.
4. **Serialized `inFlightWrites` fencing against sign-out (#5)**: Replaced single-op `inFlightCommit` with `inFlightWrites: Set<Promise<void>>` tracking every async `saveSession`, `saveRoomKey`, and `registerAdmittedMachine` write; `signOut()` drains all in-flight writes before `clearSession()` and cleans up any stale write that raced with `sessionGen`.
5. **Fail-closed sign-out key cleanup & tunnel eviction (#7)**: `cleanupSignedOutAccountKeys()` in `mobileAccountDiscoveryInstance.ts` now evicts open Pen tunnel sessions (`evictPenTunnelSessions()`), marks cleaned-up `PenMachine` records with `signedOutAt`, and returns `{ ok: boolean }` instead of swallowing SecureStore errors; `signOut()` surfaces `sign_out_failed` + durable invalidation if key cleanup fails.
6. **Re-admission after sign-out (#9)**: `buildDiscoveredMachines()` treats `signedOutAt` machines as `alreadyPaired: false` (`signedOut: true`) so re-signing into the same account presents 1-tap SAS re-admission instead of an unconnectable `Open` button.

### Runtime Discovery & Final Verification

- **Dev deep-link channel bug caught on Release Hermes simulator**: `resolvePenPairingDeepLink()` in `apps/mobile/src/features/connection/penPairingLink.ts` previously hardcoded `goat2://pair?pen=...` when reconstructing bare `params.pen`, causing `GOAT 2 Dev` Release Hermes builds to reject valid `goat2-dev://pair?pen=...` links as cross-channel. Fixed to reconstruct with `channel === "dev" ? "goat2-dev" : "goat2"` while preserving explicit full URLs so cross-channel paste/scan still fails closed; added 3 regression tests in `apps/mobile/src/features/connection/penPairingLink.test.ts`.
- **Account screen visibility fix**: Moved `<MobileAccountDiscoverySection />` above the `!primaryEnv` branch in `apps/mobile/src/features/settings/SettingsAccountRouteScreen.tsx` so mobile account discovery remains accessible after pairing a machine.
- **Fresh verification passed on exact final code**:
  - Go: `cd pen && go vet ./... && go test -count=1 ./mobile ./internal/daemon` (targeted phone admission + room key + account auth suites); `cd apps/mobile/modules/goat-pen/go && go test -count=1 ./...`.
  - Rust: `cargo test -p goat2-host-mesh --lib -- account_join phones` (34/34), `cargo test -p goat2-host-ws --lib -- account` (27/27), `cargo clippy -p goat2-host-mesh -p goat2-host-ws -p goat2-contracts -p goat2-host-ports --all-targets -- -D warnings`, `cargo fmt --all --check`, `crates/goat2-host-core/src` net lines `0` (`+2/-2`), `0 .dSYM` bundles.
  - Mobile & Web TS: `pnpm --filter @goat/mobile typecheck`, 9 mobile test files / 99 tests (including `hermesRuntimeSafety.test.ts` 4/4 and `catalogs.test.ts` 8/8 across all 9 locales), `pnpm --filter @goat/web exec vp test run src/onboarding/accountJoinDock.test.tsx`, `pnpm check:ratchets` (0/0 >1000-line files, 0/0 bailouts, 0/0 layer violations), `pnpm check:i18n` (9 languages, 0 missing keys).
  - Release Hermes iOS Simulator (`GOAT Dev iPhone`): built `GOAT2Dev.app` (`-configuration Release -sdk iphonesimulator`, ad-hoc simulator signing), paired over real Pen (`dev` channel) to an isolated scratch `goat2-host` via `scripts/mobile-paired-e2e.ts` (Replay (dev) seeded threads + GOAT Bot, zero live `~/.goat2` access), captured populated screenshots of `Pair another machine`, `Environments`, and `Settings -> Account` (note: used headless `xcodebuild test-without-building` XCUITest + `xcrun simctl io screenshot` fallback because `goat_screen_run` is disallowed in this lane brief).
- **NOT RUN**:
  - Live external `auth.trygoat.ai` OAuth/PKCE browser round-trip against production Google/GitHub IdPs (external auth service credentials/redirect allowlist verification requires live deployment; covered by unit/contract tests and explicit device-code fallback).
  - Android emulator (`goat-dev`) Gradle build & runtime capture (Kotlin bridge compiled/reviewed statically; iOS Release Hermes verified end-to-end).
  - Full workspace `cargo test --workspace` and full cross-platform CI (deferred to PR fast CI / merge-wave `scripts/ci-full.sh`).
