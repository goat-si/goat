# GOAT 2 Native (SwiftUI + Jetpack Compose): Architecture, 100% Feature Parity Matrix & Rust FFI Gap Spec

- **Date:** 2026-12-18
- **Base Commit (`origin/goat2`):** `5ff904673ea7e60b1090e64ea14ac999e771f056`
- **Scope:** Clean-room architecture RFC & execution plan (docs-only; zero production code edits)
- **Apps:** `apps/mobile-ios` (pure SwiftUI + UIKit/CoreText modules) & `apps/mobile-android` (pure Jetpack Compose + Android View/Canvas modules), backed by `crates/goat2-client-core` + `crates/goat2-client-cache` + `crates/goat2-client-ffi` (UniFFI) + `crates/goat2-mobile-transport` + `crates/goat2-client-markdown`

---

## Executive Summary

`apps/mobile` has already migrated its hottest paths off JavaScript and Go:
- **Zero Go runtime on phone**: Pen transport, pairing, HTTP/media, sleep ingress, and encrypted offline outbox run strictly in Rust (`crates/goat2-mobile-transport` + `crates/goat2-client-ffi`, see `docs/design/devlog/2026-12-18-mobile-pen-l3a-rust-only-runtime.md` and `docs/design/devlog/2026-12-18-mobile-pen-l3b-delete-go.md`).
- **Existing native UI & C rendering capital**: `apps/mobile/modules/` already holds **26,966 lines of Swift** (`22,775` production + `4,191` test), **29,974 lines of Kotlin** (`21,264` production + `8,710` test), **119,615 lines of C/H/.inc** (tree-sitter syntax highlighting + `libghostty-vt` headers), and **1,081 lines of ObjC++/C++** across 14 modules.
- **Remaining React Native / Hermes tax**: Business logic, connection orchestration, state atoms, persistence, and UI shell still span **3,130+ files** under `apps/mobile/src/` (including `21,887` non-test LOC in `src/connection` + `src/persistence`, `21,306` in `src/state`, `19,866` in `src/lib`) plus `168,467` non-test LOC in shared TypeScript client packages (`packages/client-runtime/src` `103,914` LOC + `packages/goat2-client/src` `64,553` LOC).

**GOAT 2 Native** replaces the React Native / Expo / Hermes runtime with two thin, idiomatic native shells (`apps/mobile-ios` and `apps/mobile-android`) over a single shared Rust UniFFI library (`goat2-client-ffi`) and shared Expo-free SwiftPM / Android Gradle libraries extracted from `apps/mobile/modules/`. It ships first side-by-side under `si.goat.goat2.native` for direct cold-start, RAM, and 120Hz responsiveness comparison against `si.goat.goat2.mobile`, then cuts over in place to `si.goat.goat2.mobile` with **zero data loss** and **zero re-pairing** once 100% parity is verified.

```mermaid
flowchart TB
  subgraph UI["Thin Native UI Shells (Zero Duplicated State Machines)"]
    IOS["apps/mobile-ios\nPure SwiftUI + NavigationStack/SplitView\n(WidgetKit, ShareExt, WatchOS)"]
    AND["apps/mobile-android\nPure Jetpack Compose + Material 3\n(Glance Widgets, Share Intent, FCM)"]
  end

  subgraph MODS["Shared Expo-Free Native UI & OS Libraries (Extracted from apps/mobile/modules/)"]
    SPM["native/ios/Packages/GoatMobileKit\n(SwiftPM: Feed, Diff, Composer, Terminal,\nBotRoster, Highlights, Suspension, Biometrics)"]
    GRADLE["native/android/libs/*\n(Gradle Android Libraries: Feed, Diff, Composer,\nTerminal, BotRoster, Highlights, Suspension, Biometrics)"]
  end

  subgraph RUST["Single Shared Rust Megazord (crates/goat2-client-ffi via UniFFI)"]
    FFI["goat2-client-ffi\n(Sync FFI + Foreign Callbacks)"]
    CORE["goat2-client-core\n(Engine, Projectors, Governor, RPC, Outbox)"]
    CACHE["goat2-client-cache\n(SQLite WAL + Quiescence + OPT-20 Shell Store)"]
    TRANS["goat2-mobile-transport\n(Noise IK + ML-KEM-768, PathRace, Tunnel v2, HTTP/Media)"]
    MD["goat2-client-markdown\n(Streaming Markdown + Link Classifier)"]
    FFI --> CORE
    FFI --> CACHE
    FFI --> TRANS
    FFI --> MD
  end

  IOS --> SPM --> FFI
  AND --> GRADLE --> FFI
```

### Alignment with In-Flight Client Optimization Tracks

All M1 Rust FFI work builds directly on `origin/goat2` (`5ff904673ea7e60b1090e64ea14ac999e771f056`) and accounts for four concurrent client-core optimization milestones (none yet merged on `5ff904673`, so M1 slices must treat their contracts as first-class design targets and rebase cleanly as they land):

| Optimization | Scope & Architectural Impact on GOAT 2 Native |
|---|---|
| **OPT-1 (#6371)** | Weak native bridge lifecycles + SQLite WAL quiescence hardening (`goat2-client-cache` + `NativeSuspension`). Ensures zero retain cycles in Swift/Kotlin FFI callbacks and guarantees `0xdead10cc`-free iOS suspension (`openConnectionCount() == 0`). |
| **OPT-7 (#6391)** | 48 ms streaming delta coalescer + 250 ms offscreen backpressure in `ClientCoreEngine` / `FrameBatcherHandle`. Native SwiftUI/Compose views consume bounded, coalesced patches without main-thread churn during multi-agent streaming. |
| **OPT-15 (#6392)** | Zero-copy media spill to disk + streaming upload progress callbacks in `PenHttpMedia` (`crates/goat2-client-ffi/src/pen_http_media_ffi.rs`). Eliminates base64 bridge overhead for large photos, videos, and file attachments in both Swift and Kotlin. |
| **OPT-20** | Unified Rust shell store inside `goat2-client-cache` (`kv_entries` + `shell_cards` + FTS5 full-text search + persistent `CardIndexes`). Replaces RN's split `goat-hot-shell.db` + `goat-client.db` SQLite databases with a single WAL-quiesced Rust store. |

---

## 1. Side-by-Side Preview & Zero-Data-Loss Cutover Contract

### 1.1 Bundle / Application ID & Identity Split

Current RN identities are defined in `packages/goat2-client/src/shared/mobileAppIdentity.ts:20-58` and wired in `apps/mobile/app.config.ts:156-358`. GOAT 2 Native introduces a dedicated side-by-side preview identity so both apps install concurrently on the same device without colliding on URL schemes, Keychain access groups, App Groups, or Android UIDs, then assumes the production identity at M5 cutover.

| Dimension | RN Production (`apps/mobile`, today) | Native Preview (`M2`–`M4` side-by-side) | Native Dev (`M2`–`M5` local debug) | Native Production (`M5` cutover) |
|---|---|---|---|---|
| **Display Name** | `GOAT 2` | `GOAT 2 Native` | `GOAT 2 Native Dev` | `GOAT 2` |
| **iOS Bundle ID** | `si.goat.goat2.mobile` | `si.goat.goat2.native` | `si.goat.goat2.native.dev` | `si.goat.goat2.mobile` |
| **Android `applicationId`** | `si.goat.goat2.mobile` | `si.goat.goat2.native` | `si.goat.goat2.native.dev` | `si.goat.goat2.mobile` |
| **Apple Team ID** | `U9ATA49N28` | `U9ATA49N28` | `U9ATA49N28` | `U9ATA49N28` |
| **URL Scheme** | `goat2` | `goat2-native` | `goat2-native-dev` | `goat2` |
| **iOS Keychain Access Group** | `$(AppIdentifierPrefix)si.goat.goat2.mobile` (`U9ATA49N28.si.goat.goat2.mobile`) | `$(AppIdentifierPrefix)si.goat.goat2.native` | `$(AppIdentifierPrefix)si.goat.goat2.native.dev` | `$(AppIdentifierPrefix)si.goat.goat2.mobile` |
| **iOS App Group** | `group.si.goat.goat2.mobile` | `group.si.goat.goat2.native` | `group.si.goat.goat2.native.dev` | `group.si.goat.goat2.mobile` |
| **iOS Extensions** | `.widgets`, `.sharing` (+ optional watch) | `.widgets`, `.sharing` | `.widgets`, `.sharing` | `.widgets`, `.sharing` (+ optional watch) |
| **Pen Relay Channel** | `PenChannel.RELEASE` | `PenChannel.RELEASE` | `PenChannel.DEV` | `PenChannel.RELEASE` |
| **Deployment Floor** | iOS `18.0`, Android `minSdk 24` | iOS `18.0`, Android `minSdk 24` | iOS `18.0`, Android `minSdk 24` | iOS `18.0`, Android `minSdk 24` |

**Critical `PenChannel` Trap**: Today `GoatPenRsModule.swift:58`, `GoatPenRs+Pairing.swift:65`, `GoatPenRs+HttpMedia.swift:49`, `GoatPenRsModule.kt:59`, `GoatPenRsPairing.kt:273`, and `GoatPenRsHttpMedia.kt:41` select `.dev` only when the bundle/package ID starts with `"si.goat.goat2.mobile.dev"`. Shared native initialization MUST derive `PenChannel` from an explicit build configuration flag (`GOAT_PEN_CHANNEL=dev|release` or suffix `.dev`) so `si.goat.goat2.native` uses `PenChannel.RELEASE` (production relays) while `si.goat.goat2.native.dev` uses `PenChannel.DEV`.

**Preview Backend, OAuth & Push Provisioning Prerequisites (`si.goat.goat2.native`)**:
- **OAuth & Sign in with Apple**: Register `goat2-native://oauth/callback`, `goat2-native://oauth/connector-callback` (and `goat2-native-dev://...`), plus Apple Sign-In service/App ID `si.goat.goat2.native` in GOAT Cloud backend redirect & audience allowlists before M3 preview sign-in testing.
- **Push Routing (APNs / FCM) & Preview APNs Topic Strategy**: Today `crates/goat2-mobile-transport/src/svc/push.rs:243-258` sends no bundle ID / `apnsTopic` in the push registration body or Ed25519 proof, and the relay APNs sender (`pen/internal/relayserver/push_apns.go:44,307`) stamps a single configured `apns-topic` (`si.goat.goat2.mobile`).
  - **Chosen Preview Decision (`M3`–`M4`)**: Route `si.goat.goat2.native` preview builds to a dedicated preview relay instance configured with `APNsConfig.Topic = "si.goat.goat2.native"` (and add `si.goat.goat2.native` to Firebase `google-services.json` for Android FCM). This requires **zero** wire/proof protocol changes for a temporary preview bundle ID, because M5 cutover returns to `si.goat.goat2.mobile`.
  - *(Optional Alternative if sharing the production relay)*: Extend registration & proof in `crates/goat2-mobile-transport/src/svc/push.rs:243-258`, parser/strictjson in `pen/internal/relayserver/push_http.go` & `pen/internal/strictjson/strictjson.go`, device store/journal & target routing in `pen/internal/relayserver/{push.go,push_provider.go,push_apns.go}`, plus Go relay tests (`go test ./internal/relayserver/...`).

**Side-by-Side Isolation Rule**: During `M2`–`M4`, `si.goat.goat2.native` intentionally uses its own Keychain access group, App Group, and Android UID/sandbox so side-by-side benchmarking cannot corrupt or race the user's daily-driver `si.goat.goat2.mobile` install. Preview testers pair once (or sign in via GOAT Cloud Account).

### 1.2 iOS Keychain Cutover Contract (`U9ATA49N28.si.goat.goat2.mobile`)

At M5 cutover, `apps/mobile-ios` ships under bundle ID `si.goat.goat2.mobile` with the exact same `keychain-access-groups` entitlement (`apps/mobile/app.config.ts:290-292`):
```xml
<key>keychain-access-groups</key>
<array>
  <string>$(AppIdentifierPrefix)si.goat.goat2.mobile</string>
</array>
```

#### Trap 1: `expo-secure-store` (~58.0.2) Exact Keychain Attributes & Locked-Boot Gate
`apps/mobile` accesses `expo-secure-store` exclusively through `apps/mobile/src/persistence/namespaced-secure-store.ts:1-63` (`secureStore` and `nativeSecretStore`), passing **no** custom `keychainService` or `accessGroup`. On iOS, `expo-secure-store@58.0.2` writes `kSecClassGenericPassword` items with:
- `kSecAttrAccessGroup`: default first group (`U9ATA49N28.si.goat.goat2.mobile`)
- `kSecAttrService`: `"app:no-auth"` (default when `requireAuthentication` is not set; `"app:auth"` when true; plus legacy `"app"` fallback)
- `kSecAttrAccount` & `kSecAttrGeneric`: UTF-8 bytes of the logical key name
- `kSecAttrAccessible`: default **`kSecAttrAccessibleWhenUnlocked`** (NOT `AfterFirstUnlock`!), **except** two keys explicitly written with `WHEN_UNLOCKED_THIS_DEVICE_ONLY` (`kSecAttrAccessibleWhenUnlockedThisDeviceOnly`):
  1. `goat.mobile.display.key.v1` (`apps/mobile/src/installDisplayCache.ts:19-27`)
  2. `goat.voice.environment-grant.v1` (`apps/mobile/src/features/voice-input/voiceGrant.ts:14-15`)

Because `kSecAttrAccessibleWhenUnlocked` items are unreadable during a locked background launch (silent push / background fetch), `apps/mobile/src/lib/protectedData.ts:10-36` gates startup secret reads until `UIApplication.shared.isProtectedDataAvailable` (or `protectedDataDidBecomeAvailableNotification` / foreground activation). `apps/mobile-ios` MUST preserve this exact `whenProtectedDataAvailable` gate AND ship a `LegacyExpoSecureStoreReader` (Swift `Security.framework`) querying `kSecAttrService` in order `["app:no-auth", "app"]` with matching `kSecAttrAccount` / `kSecAttrGeneric`, preserving `kSecAttrAccessibleWhenUnlockedThisDeviceOnly` on the two device-only keys.

#### Trap 2: Direct `SecItem*` Biometric Approval Keys (Outside `expo-secure-store`)
`apps/mobile/modules/goat-native-controls/ios/ApprovalSigningKeys.swift:18-20` stores the QR/device approval Ed25519 keypair directly in Keychain:
- Private seed: `kSecAttrService = "si.goat.mobile.approvalSignKey.v1"`, `kSecAttrAccount = "default"`, protected with `SecAccessControlCreateWithFlags(..., kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly, .biometryCurrentSet)` (`ApprovalSigningKeys.swift:152-167`).
- Public key: `kSecAttrService = "si.goat.mobile.approvalSignPub.v1"`, `kSecAttrAccount = "default"`, `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly` (`ApprovalSigningKeys.swift:172-178`).

Reusing `ApprovalSigningKeys.swift` verbatim guarantees existing biometric approval bindings continue signing across cutover without re-provisioning.

#### Complete Inventory of Keychain / SecureStore Keys Read & Written by `apps/mobile`

| Category | Exact Key / Prefix | Source (`path:line`) | Cutover Action |
|---|---|---|---|
| **Pen Machines & Pairing** | `goat.pen.machines` (JSON node ID index) | `apps/mobile/src/connection/penMachines.ts:55` | **MUST preserve** |
| | `goat.pen.machine.<nodeId>` (Pen machine record + `phoneKeyRef`) | `apps/mobile/src/connection/penMachines.ts:56` | **MUST preserve** |
| | `goat.pen.pairings` (JSON node ID index) | `apps/mobile/src/connection/penSecureItems.ts:79` | **MUST preserve** |
| | `goat.pen.pairing.<nodeId>` (pairing record) | `apps/mobile/src/connection/penSecureItems.ts:79`, `penPairing.ts:136` | **MUST preserve** |
| | `goat.pen.key.<publicKey>` (raw Noise private key; `nativeSecretStore`) | `apps/mobile/src/connection/penSecureItems.ts:10`, `penPairing.ts:116,226` | **MUST preserve** |
| **Connection Catalog Secrets** | `goat.connection-catalog.v1` (legacy monolithic fallback) | `apps/mobile/src/connection/catalog-store.ts:33` | **MUST read-migrate** |
| | `goat.connections` (legacy v0 connections fallback) | `apps/mobile/src/connection/catalog-store.ts:34`, `mobile-storage.ts:17` | **MUST read-migrate** |
| | `goat.secret.phone-identity.v1` | `apps/mobile/src/connection/catalog-store.ts:35` | **MUST preserve** |
| | `goat.secret.home-token.v1` | `apps/mobile/src/connection/catalog-store.ts:36` | **MUST preserve** |
| | `goat.secret.cred.<encConnectionId>` (encoded via `encodeSecureKeySegment`) | `apps/mobile/src/connection/catalog-store.ts:37,56-65` | **MUST preserve** |
| | `goat.secret.dpop.<encEnvironmentId>` (encoded via `encodeSecureKeySegment`) | `apps/mobile/src/connection/catalog-store.ts:38,67-69` | **MUST preserve** |
| **Cloud Account & Relay Auth** | `goat.mobile.cloud.meta.v1` (+ chunked `metaPartKey(slot, index)`) | `apps/mobile/src/features/cloud/mobileCloudSession.ts:24,468` | **MUST preserve** |
| | `goat.mobile.cloud.noiseKey.v1` | `apps/mobile/src/features/cloud/mobileCloudSession.ts:25` | **MUST preserve** |
| | `goat.mobile.cloud.roomKey.v1` | `apps/mobile/src/features/cloud/mobileCloudSession.ts:26` | **MUST preserve** |
| | `goat.mobile.cloud.entitlement.v1` | `apps/mobile/src/features/cloud/mobileCloudSession.ts:27` | **MUST preserve** |
| | `goat.cloud.dpop-proof-key` | `apps/mobile/src/features/cloud/dpop.ts:76` | **MUST preserve** |
| | `goat.cloud.relay-access-tokens` | `apps/mobile/src/features/cloud/managedRelayTokenStore.ts:7` | **MUST preserve** |
| **Offline Approval Outbox** | `goat.offline-outbox.dek.<encodeURIComponent(envId)>` (32-byte hex AES DEK) | `apps/mobile/src/persistence/encrypted-offline-store.ts:90-91` | **MUST preserve** (missing DEK = fail-closed wipe!) |
| **Biometric QR Approval** | `si.goat.mobile.approvalSignKey.v1` / `si.goat.mobile.approvalSignPub.v1` (`account="default"`) | `apps/mobile/modules/goat-native-controls/ios/ApprovalSigningKeys.swift:18-20` | **MUST preserve** |
| **Push & Device Identity** | `goat.pen.push.registrations` | `apps/mobile/src/features/agent-awareness/penPushRuntime.ts:16` | **MUST preserve** |
| | `goat.agent-awareness.device-id` | `apps/mobile/src/persistence/mobile-storage.ts:18` | **MUST preserve** |
| | `goat.analytics.device-id` | `apps/mobile/src/persistence/mobile-storage.ts:19` | **MUST preserve** |
| | `goat.agent-awareness.registration` | `apps/mobile/src/persistence/mobile-storage.ts:20` | **MUST preserve** |
| | `goat.notifications.permission-prompted` | `apps/mobile/src/features/agent-awareness/notificationPermissionPrompt.ts:12` | Preserve (UX) |
| **Preferences & UI State** | `goat.preferences`, `goat.preferences.fallback` | `apps/mobile/src/persistence/mobile-preferences.ts:34-35` | Read-migrate to OPT-20 KV |
| | `goat.recent-thread-shortcuts` | `apps/mobile/src/persistence/mobile-storage.ts:21` | Preserve (UX) |
| | `goat.voice.environment-grant.v1` (`WHEN_UNLOCKED_THIS_DEVICE_ONLY`) | `apps/mobile/src/features/voice-input/voiceGrant.ts:14-15` | **MUST preserve** (paired with `<Documents>/goat-voice-grant-id`) |
| | `goat.mobile.display.key.v1` (`WHEN_UNLOCKED_THIS_DEVICE_ONLY`) | `apps/mobile/src/installDisplayCache.ts:19-27` | Preserve (cache key) |
| | `goat.bot-name-row-dismissed.v1`, `goat.pool-failovers-dismissed.v1`, `goat.permission-update.v1`, `memory-undo-queue` | `apps/mobile/src/features/goat-bot/mobileBotNameRowDismissed.ts:15`, `apps/mobile/src/features/goat-bot/pool/mobilePoolDismissed.ts:6`, `apps/mobile/src/features/connection/permissionUpdateNotice.ts:13`, `apps/mobile/src/features/settings/memoryUndoQueue.ts:4` | Preserve (UX) |
| | Legacy `migratingStorage` prefix aliases (`@goat2/client-runtime/storage-migration`) | `apps/mobile/src/persistence/namespaced-secure-store.ts:2,7` | Read-only fallback on migration |

*(Note: `goat.mobile.pen_transport.v1` [`apps/mobile/src/connection/penTransportSwitch.ts:13`] and `goat.mobile.pen_services.v1` [`apps/mobile/src/lib/penServicesSwitch.ts:20`] are **active crash-latch keys stored in `goat-hot-shell.db`** [protecting the direct-hints file load and opt-in Rust outbox], NOT SecureStore items; they are preserved/imported in Section 1.4.)*

### 1.3 Android Signing, Keystore, Backup Exclusions & `SharedPreferences` Cutover Contract

1. **Signing Key Continuity (Non-Negotiable)**:
   - Play Store / internal track upgrades to `si.goat.goat2.mobile` MUST sign the uploaded AAB with the existing Google Play **upload key** so Google Play signs the delivered APK with the exact same **Play App Signing key** (which binds the package's Android UID and `AndroidKeyStore`). Direct sideload APKs MUST be signed with the exact same release signing certificate verified by `ApkSignatureVerifier.kt` (`apps/mobile/modules/goat-android-updater/`).
   - Changing the on-device signing certificate or `applicationId` breaks `AndroidKeyStore` decryption and blocks in-place upgrades.
   - `versionCode` in `apps/mobile-android` MUST monotonically exceed the highest shipped RN `si.goat.goat2.mobile` `versionCode`.

2. **Trap 3: `expo-secure-store` (~58.0.2) Format, Legacy Aliases & Auto Backup Exclusions**:
   - On Android, `expo-secure-store@58.0.2` does NOT use `androidx.security.crypto.EncryptedSharedPreferences`. It writes to `SharedPreferences("SecureStore", Context.MODE_PRIVATE)` using key format `"key_v1-" + logicalKey` (plus unprefixed `logicalKey` for older entries).
   - Each value is a JSON envelope `{"ct":"<base64>","iv":"<base64>","tlen":128,"scheme":"aes"}` encrypted via `AndroidKeyStore` AES-256-GCM under alias `"AES/GCM/NoPadding:key_v1:keystoreUnauthenticated"` — **or** on older installs, the legacy unsuffixed alias `"AES/GCM/NoPadding:key_v1"` (and optional `hybrid` RSA+AES fallback).
   - **Cutover Migration**: `apps/mobile-android` stores new secrets in `EncryptedSharedPreferences` (`androidx.security.crypto`, `MasterKey.KeyScheme.AES256_GCM`, file `"goat2_native_secure_prefs"`) AND ships a `LegacyExpoSecureStoreMigrator` that probes both `"AES/GCM/NoPadding:key_v1:keystoreUnauthenticated"` and legacy unsuffixed `"AES/GCM/NoPadding:key_v1"` (plus RSA hybrid fallback and unprefixed keys) in `SharedPreferences("SecureStore")`, decrypting every key in Section 1.2 into `EncryptedSharedPreferences` before setting `migrated_from_expo_secure_store_v1`. Legacy `SecureStore` is only retained for **pre-mutation** safety; see the One-Way Cutover & Rollback Policy in Section 1.4.
   - **Mandatory Auto Backup & D2D Exclusions**: Because `AndroidKeyStore` keys are non-exportable, `apps/mobile-android` MUST declare `android:fullBackupContent="@xml/backup_rules"` and `android:dataExtractionRules="@xml/data_extraction_rules"` (API 31+) excluding `SecureStore.xml`, `goat2_native_secure_prefs.xml`, `si.goat.mobile.approvalSignKey.prefs.v1.xml`, and `goat-conversation-cache/` from cloud backup and device-to-device transfer so restored devices never crash-loop on `AEADBadTagException`.

3. **Direct AndroidKeyStore & Native `SharedPreferences` Preserved Verbatim**:
   - **Biometric QR Approval Key** (`apps/mobile/modules/goat-native-controls/android/src/main/java/expo/modules/goatnativecontrols/GoatApprovalSigningModule.kt:289-290`):
     - `AndroidKeyStore` alias: `"si.goat.mobile.approvalSignKey.aes.v1"` (AES-256-GCM, `AUTH_BIOMETRIC_STRONG`, `setInvalidatedByBiometricEnrollment(true)`).
     - `SharedPreferences("si.goat.mobile.approvalSignKey.prefs.v1", MODE_PRIVATE)`: keys `"wrappedSeed"` and `"signPub"` (unpadded base64url).
   - **Pen LAN Discovery**: `SharedPreferences("si.goat.mobile.pen", MODE_PRIVATE)` (`PenLanDiscovery.kt:28`); iOS `UserDefaults.standard` (`PenLANDiscovery.swift:52`).
   - **Agent Notifications**: `SharedPreferences("t3-agent-notifications", MODE_PRIVATE)` (`AgentNotifications.kt:47`).
   - **Widget Expiry**: `WidgetExpiryReceiver` `SharedPreferences` (`apps/mobile/modules/goat-widget-expiry/android/src/main/java/expo/modules/goatwidgetexpiry/WidgetExpiryReceiver.kt:21`).

### 1.4 Shared Rust SQLite Cache, Legacy Disk Store Migration & Rollback Contract

`apps/mobile` currently maintains **three SQLite databases** plus twelve file-backed/App-Group stores under `Documents`, `Application Support`/`noBackupFilesDir`, `group.si.goat.goat2.mobile`, and `Cache`. Ignoring legacy `expo-sqlite` databases, container-rebased attachment paths, or unsent local outboxes risks losing paired machine metadata, drafts, queued messages, or revocation tombstones.

| Store | Platform Path | Owner & Format | Cutover Strategy |
|---|---|---|---|
| **Rust Conversation Cache (`goat2-client-cache`)** | **iOS:** `<Application Support>/goat-conversation-cache/conversations.sqlite` (+ `-wal`, `-shm`), `completeUntilFirstUserAuthentication`, `isExcludedFromBackup = true` (`GoatConversationCacheHost.swift:15-59`)<br>**Android:** `<context.noBackupFilesDir>/goat-conversation-cache/conversations.sqlite` (+ `-wal`, `-shm`) (`GoatConversationCacheModule.kt:27-30`, `GoatConversationCacheHost.kt:104-105`) | Rust `ConversationCache` (`crates/goat2-client-cache/src/store.rs`, currently schema v1 `scopes` + `deltas`; OPT-20 adds `kv_entries`, `shell_cards`, FTS5, `CardIndexes`) | **Shared directly in-place** with identical path, protection class, and `NativeSuspension` quiescence (OPT-1 #6371). **Schema v2 Compatibility**: `store.rs:32-48` rejects `user_version != SCHEMA_VERSION` with `UnsupportedSchema(other)`. Schema-v2 rollback is ONLY valid back to an RN release already compiled with OPT-20 schema v2; for pre-OPT-20 v1 RN installs, Native MUST place OPT-20 shell/KV tables in a sibling `shell-store.sqlite` (leaving `conversations.sqlite` at `user_version = 1` until post-soak) so a pre-mutation cold rollback to v1 RN cannot hit `UnsupportedSchema(2)`. |
| **Legacy Hot Shell DB (`goat-hot-shell.db`)** | **iOS:** `<Documents>/SQLite/goat-hot-shell.db`<br>**Android:** `<filesDir>/SQLite/goat-hot-shell.db` (`expo-sqlite` default DB dir) | Table `hot_shell_kv (key, value, updated_at)` (`hot-shell-store.ts:8,143-147`). Holds **`goat.catalog.metadata.v2`** (non-secret connection targets, profiles, hub ID, lastSeen; `catalog-store.ts:20,48-54`), `hot-shell:v1`, and active crash latches `goat.mobile.pen_transport.v1` / `goat.mobile.pen_services.v1`. | **CRITICAL one-time import at first launch** into Rust OPT-20 store (`kv_entries` + `shell_cards`). Without importing `goat.catalog.metadata.v2`, sharded Keychain credentials lose target/profile metadata; importing the two crash-latch keys preserves direct-hint/outbox crash protection. |
| **Legacy Client DB (`goat-client.db`)** | **iOS:** `<Documents>/SQLite/goat-client.db`<br>**Android:** `<filesDir>/SQLite/goat-client.db` (`mobile-database-migration.ts:6`) | Schema v2 (`mobile-database.ts:386-423`): `client_preferences` (singleton JSON incl. PR saved views), `note_outbox`, `client_cache` (incl. `kind = 'pull-request'` via `pull-request-cache-store.ts:16-28`), `shell_cache_rows`. | **One-time import** of `client_preferences` (including PR saved views) and unsent `note_outbox` rows into the Rust store, then clear imported `note_outbox` rows after atomic commit. (`client_cache` / `shell_cache_rows` are warm caches re-hydrated on connect.) |
| **Composer Drafts, PR Review Drafts, Staged Attachments & Pending Camera Capture** | **iOS & Android:** `<Documents>/composer-drafts/drafts.json` (`use-composer-drafts.ts:109-111,687-689`), `<Documents>/pull-request-drafts/drafts.json` (`usePullRequestReviewDraft.ts:30-32`), `<Documents>/t3-composer-attachments/` (`composerAttachmentFiles.ts:1`, `composerImages.ts:66,133`), `<Documents>/composer-camera-pending.json` (`composerImages.ts:452,459`) | Unsent composer drafts, unsent PR review drafts, copied attachment binaries, and interrupted camera captures | **One-time import** of both `drafts.json` files into Rust `ComposerOutboxHandle` followed by persisted-state cleanup (see Crash-Safe Cutover State Machine below). **CRITICAL iOS Container Rebasing**: iOS rotates the `/Containers/Data/Application/<UUID>/Documents` path on app update; Native MUST port `resolveOwnedComposerAttachmentFileUri` (`apps/mobile/src/lib/composerAttachmentFiles.ts:102-125`) to rebase persisted `t3-composer-attachments/` URIs onto the current `Documents` directory. |
| **Queued Thread Messages, Bot Outbox, Bot Reply Owner & Triage Outbox** | **iOS & Android:** `<Documents>/thread-outbox/<messageId>.json` (`thread-outbox-storage.ts:12,66,130-135`), `<Documents>/goat-bot-outbox/` (`goatBotOutboxStore.ts:140,144`), `<Documents>/bot-reply-<encKey>.json` (`replyOverrideOwner.ts:23`), `<Documents>/thread-triage-outbox.json` (`thread-triage-outbox-storage.ts:15`) | Unsent queued thread messages, queued bot chat messages, reply-override ownership markers, and unsynced settle/snooze triage actions | **Persisted-state import + cleanup** into Rust `outbox_entries` (completed idempotently before any outbox dispatch starts), so offline messages and triage actions are neither lost on upgrade nor replayed twice. |
| **Incoming Share Extension Drafts & Pre-Ingest App Group Queue** | **iOS & Android:** `<Documents>/incoming-shares/<id>.json` (+ `.bak`, `incoming-share-storage.ts:7,28-46`); **iOS App Group:** `group.si.goat.goat2.mobile` (`expo-sharing` pre-ingest `UserDefaults` / files written by `si.goat.goat2.mobile.sharing` before main-app launch) | Pending shares already ingested into `Documents` AND unread shares staged in the App Group container by the RN Share Extension before cutover | **Drain both** the `group.si.goat.goat2.mobile` pre-ingest `UserDefaults`/files and `<Documents>/incoming-shares/` into Native's incoming share inbox via the crash-safe migration state machine before normal startup. |
| **Pen Direct Hints File** | **iOS:** `<Application Support>/goat-pen-direct-addrs.json` (`PenDirectHintOwnership.swift:26-28`)<br>**Android:** `<noBackupFilesDir>/goat-pen-direct-addrs.json` (`PenDirectHintOwnership.kt:61`) | Rust `PenDirectHintCache` (`crates/goat2-client-ffi/src/pen_direct_hints_ffi.rs`) | **Shared directly in-place.** |
| **Encrypted Offline Approval Outbox** | **iOS & Android:** `<Documents>/offline-outbox/<encodeURIComponent(envId)>.{sealed,tombstone.json}` (`encrypted-offline-store.ts:86-91,318-333`) | AES-256-GCM sealed state + crash-safe tombstone JSON (DEK in Keychain/Keystore at `goat.offline-outbox.dek.<encEnvId>`) | **Shared directly in-place.** Preserving tombstones + wipe generations prevents replaying revoked approvals! |
| **Voice Consent Marker** | **iOS & Android:** `<Documents>/goat-voice-grant-id` (`voiceGrant.ts:16`) | Plain marker paired with `goat.voice.environment-grant.v1` | **Shared directly in-place.** |
| **Pen Media & Preview Caches** | `<Cache>/goat-pen-media-cache/` (+ `videos/`, `penHttpTunnel.ts:40-41`), app chip icons & attachment preview caches | Evictable disk media cache (aligned with OPT-15 #6392 spill dir) | Reused or regenerated automatically on demand. |

**Crash-Safe Cutover State Machine & Rollback Policy (Preventing Stale Secret / Outbox Replay)**:
- A Rust SQLite commit **cannot** atomically delete OS files, clear `expo-sharing` App Group `UserDefaults`, or mutate Keychain/`SharedPreferences` in one cross-store transaction. Leaving legacy outboxes, triage files, or rotated secrets intact while Native mutates only its new store is also **unsafe on rollback** (downgrading to RN after Native delivered queued messages or rotated/revoked a token would replay stale outbox items or revoked credentials).
- **Required Multi-Phase Migration Contract**:
  1. **Persisted Cleanup State (`kv_entries` migration checkpoint)**: Drive first-launch cutover through durable phases (`importing` → `imported_pending_cleanup` [recording the exact manifest of legacy file paths, `goat-client.db` `note_outbox` keys, and App Group `expo-sharing` keys to remove] → `complete`).
  2. **Idempotent Restart Before Dispatch**: On every launch where phase != `complete`, Native MUST resume and finish the idempotent cleanup manifest (deleting already-imported legacy outbox/triage/draft/share files, clearing consumed `expo-sharing` App Group `UserDefaults`, and clearing imported `note_outbox` rows) **before** starting network reconnects or outbox delivery—so a crash at any cut point never double-imports or double-dispatches.
  3. **Credential Mutation Sync & One-Way Rollback Boundary**: Any credential rotation or revocation propagates cleanup to legacy Keychain/`SharedPreferences` slots (deleting revoked keys everywhere). **Post-mutation downgrade to RN is explicitly a one-way state boundary** for mutated state; rollback to RN is only supported either (a) pre-mutation, or (b) to an RN build compiled with OPT-20 schema v2 support (or while Native keeps `conversations.sqlite` at v1 via sibling `shell-store.sqlite`) followed by fresh host re-hydration.
  4. **Mandatory Cut-Point Crash Tests (`M1-C` + `M5`)**: Automated fault-injection tests MUST simulate process death between every phase boundary (pre-commit, post-SQLite-commit / pre-file-delete, mid-cleanup partial delete, and post-revocation) and assert zero data loss and zero duplicate delivery upon restart.

**Cutover Invariant Test (M5 Gate)**: Install RN `si.goat.goat2.mobile`, pair a Pen 2 machine + direct LAN/Tailscale machine + GOAT Cloud account, provision biometric approval key, set custom theme/preferences, save an unsent composer draft + PR review draft + staged attachment (verifying container UUID rebasing) + queued thread message + bot outbox/reply-owner file + triage action + pre-ingest App Group share, populate `conversations.sqlite` + `goat-hot-shell.db` + `goat-client.db` + offline outbox tombstone, then install Native `si.goat.goat2.mobile` over it (plus run simulated crash-restart during `imported_pending_cleanup`). Assert: zero re-pairing prompt, immediate cached roster/threads render, working biometric approval signature, preserved preferences/drafts/outboxes/shares, idempotent cleanup completion before dispatch, intact offline outbox tombstone floor, and zero `UnsupportedSchema(2)` failure.

---

## 2. Complete 100% Feature Parity Inventory (`apps/mobile/src`)

Audited against `apps/mobile/src/features/` (**40 feature directories**), `apps/mobile/src/Stack.tsx` (**95 registered routes**: 94 release + 1 dev-only `ComponentCatalog`), `apps/mobile/src/features/settings/goat-settings-screens.ts` (**8 routes**), and `apps/mobile/src/navigation/nativeHeaderTopInset.test.ts:82-214` (**103 total routes / 102 release routes**, including `NotFound` wildcard fallback).

**Tiers**:
- **Core MVP**: Required for the first `si.goat.goat2.native` TestFlight / Android Internal Beta side-by-side comparison against RN `si.goat.goat2.mobile` (cold start, RAM, scroll FPS, daily-driver thread/bot loop).
- **Full Parity**: Required before cutover replacing `si.goat.goat2.mobile` and deleting `apps/mobile`.

### 2.1 Pairing, Onboarding, Auth & Connection Management

| Feature & Surfaces | RN Source & Routes | Tier | Native Strategy |
|---|---|---|---|
| **Connection List & Hub Switcher** | `Connections`, `SettingsEnvironments` (`features/connection/ConnectionsRouteScreen.tsx`, `SettingsEnvironmentsRouteScreen.tsx`) | **Core MVP** | Pure SwiftUI / Compose over Rust `ConnectionCatalog` + `PenTransportManager` |
| **Pen 2 Pairing (QR Scan, Paste Link, Manual Code, Deep Link `Pair`)** | `ConnectionsNew`, `SettingsEnvironmentNew`, `Pair` (`ConnectionsNewRouteScreen.tsx`, `PairingScanCard.tsx`, `PairingViewCard.tsx`, `IncomingPenLinkCard.tsx`) | **Core MVP** | Pure SwiftUI (`AVCaptureSession` / `DataScannerViewController`) & Compose (`CameraX` + ML Kit / ZXing) + Rust `PenPairingService` (`pen_pairing_ffi.rs`) |
| **Direct LAN / mDNS (`_pen._tcp`) & Tailscale / MagicDNS** | `DirectConnectionSection.tsx`, `DirectConnectionView.tsx`, `LocalEnvironmentList.tsx` | **Core MVP** | Pure SwiftUI / Compose + reused `PenLANDiscovery`/`PenLanDiscovery` + `PenTailnet` + `PenDirectHintCache` |
| **GOAT Cloud Account Sign-In (Apple Sign-In, OAuth Browser, Device Login, Account Room)** | `MobileAccountSignInCard.tsx`, `features/cloud/*`, `SettingsAccount`, `SettingsAccountDelete` | **Core MVP** | Native `ASAuthorizationAppleIDProvider` / `ASWebAuthenticationSession` (iOS) & Custom Tabs (Android) + Rust `PenPairingService` (`sign_in_with_apple`, `start_device_login`, `subscribe_account_room`) |
| **QR Biometric Approval & Web Login Signing** | `features/qr-approval/QrApprovalSheet.tsx`, `biometricGate.ts`, `MeshDevicesRevokeSection.tsx`, `ActiveWebSessionsSection.tsx` | **Full Parity** | Pure SwiftUI / Compose sheet + reused `ApprovalSigningKeys` (`goat-native-controls`) |
| **Multi-Machine Fleet Switcher & Hub Nodes / SSH Host Management** | `features/fleet/FleetSwitcherSheet.tsx`, `SettingsHubNodes` (`SettingsHubNodesRouteScreen.tsx`) | **Full Parity** | Pure SwiftUI / Compose over Rust `FleetProjectorHandle` + host RPC |
| **Offline Hub Recovery & Permission Update Notices** | `OfflineHubRecoveryBanner.tsx`, `permissionUpdateNotice.ts` | **Full Parity** | Pure SwiftUI / Compose banners driven by Rust connection state |

### 2.2 4-Tab Workspace Shell & Adaptive Navigation

| Feature & Surfaces | RN Source & Routes | Tier | Native Strategy |
|---|---|---|---|
| **4-Tab Shell (`Bots`, `Threads`, `Inbox`, `Library`) + `Home` Root** | `Home` (`features/workspace/WorkspaceRootScreen.tsx`, `BotsTabScreen.tsx`, `ThreadsTabHeader.tsx`, `InboxTabScreen.tsx`, `LibraryTabScreen.tsx`, `workspace-tabs-state.ts`) | **Core MVP** (Bots + Threads + Settings entry); **Full Parity** (Inbox + Library + custom tab order) | Pure SwiftUI (`TabView` on iPhone / `NavigationSplitView` + reused `GoatSidebarTabBarView` on iPad) & Compose (`NavigationBar` / `NavigationRail` + `GoatFoldPosture` on tablets/foldables) |
| **Bots Tab & Native Bot Roster** | `BotsTabScreen.tsx`, `BotsTabNewBotSheet.tsx`, `MobileBotRosterNativeView.tsx` | **Core MVP** | Reused Expo-free `GoatBotRosterCore` (`goat-bot-roster`: 1,410L Swift / 1,555L Kotlin) + SwiftUI/Compose new-bot sheet |
| **Threads Tab (Search, Project Grouping, Filters, Pull-to-Refresh, Swipe Actions, Snooze, Archive)** | `features/home/HomeScreen.tsx`, `threadsTabFilter.ts`, `ThreadArrangementSheet.tsx`, `CustomSnoozeSheet.*`, `SettingsArchive` (`ArchivedThreadsScreen.tsx`) | **Core MVP** (list, search, filter, pull-refresh); **Full Parity** (custom snooze, arrangement, archive, saved groupings) | Pure SwiftUI `List`/`LazyVStack` & Compose `LazyColumn` over Rust OPT-20 `shell_cards` + FTS5 search |
| **Inbox Tab & Decisions Queue** | `InboxTabScreen.tsx`, `Decisions` (`features/decisions/DecisionsRouteScreen.tsx`) | **Full Parity** | Pure SwiftUI / Compose over Rust attention/decision feed |
| **Library Tab (Notes, Artifacts, Pull Requests, Media Studio, Usage, Archive)** | `LibraryTabScreen.tsx`, `features/library/*` | **Full Parity** | Pure SwiftUI / Compose hub linking to native sub-routes |
| **New Task & Add Project Flows** | `NewTaskProject`, `NewTaskEnvironment`, `NewTaskBranch`, `NewTaskThreadSettings`, `NewTaskModelPicker`, `NewTaskFiles`, `NewTaskFile`, `NewTaskAttachment`, `AddProject`, `AddProjectRepository`, `AddProjectDestination`, `AddProjectLocal`, `AddProjectNew` (13 routes) | **Core MVP** (`NewTaskProject`/`Environment`/`Branch`/`ModelPicker`); **Full Parity** (`AddProject*` 5-step wizard & draft files) | Pure SwiftUI / Compose sheets & push screens |

### 2.3 Thread Detail, Feed, Markdown, Composer, Attachments & Voice

| Feature & Surfaces | RN Source & Routes | Tier | Native Strategy |
|---|---|---|---|
| **Thread Detail & Bot Chat Feed (Streaming, Tool/Work-Log Rows, Child Cards, Code Blocks, Math)** | `Thread`, `GoatBot`, `ThreadInspectorFullscreen` (`ThreadRouteScreen.tsx`, `ThreadDetailScreen.tsx`, `GoatBotRouteScreen.tsx`, `FullscreenThreadRouteScreen.tsx`) | **Core MVP** | Reused Expo-free `GoatThreadFeedCore` (`goat-thread-feed`: 5,304L Swift / 4,734L Kotlin) + Rust `RowProjectorHandle` / `FeedReducerHandle` / `goat2-client-markdown` + `GoatHighlightsCore` (116,916L C/H) |
| **Native Composer Editor (Mentions, Context Chips, Multi-line, Enter Behavior, Draft Persistence)** | `features/threads/ThreadComposer*`, `modules/goat-composer-editor/` | **Core MVP** | Reused Expo-free `GoatComposerEditorCore` (`goat-composer-editor`: 1,613L Swift / 1,681L Kotlin) + Rust draft/outbox engine |
| **Model & Effort One-Sheet Picker & Thread Settings** | `ThreadSettingsSheet`, `ThreadModelPicker`, `NewTaskThreadSettings`, `NewTaskModelPicker`, `ComposerStatusSheet.tsx` | **Core MVP** | Pure SwiftUI / Compose 2-stage sheet (`docs/design/devlog/2026-12-18-mobile-model-effort-one-sheet-picker.md`) |
| **Attachments (Camera, Photo Picker, Document Picker, Paste, Upload Progress, Gallery, Video/PDF/Zip Viewers)** | `ThreadAttachment`, `NewTaskAttachment`, `AttachmentFileScreen.tsx`, `ZipArchiveView.tsx`, `PdfPreview.tsx` | **Core MVP** (image pick/camera + upload via OPT-15); **Full Parity** (PDF/Zip/Video viewers, drag-paste, gallery) | Native `PHPicker`/`GoatCameraCapture` & Android PhotoPicker/SAF + reused `GoatImageViewerController`/`GoatNativeFilePresentation`/`GoatNativeVideoPresentation` + Rust `PenHttpMedia` (OPT-15) + OS `PDFKit`/`PdfRenderer` |
| **Voice Dictation & Live Call (MuseDock / Live V2 / WebRTC)** | `features/voice-input/*` (`ComposerDictationControl.tsx`, `EdgeDictationPill.tsx`, `LiveCallSheet.tsx`, `LiveDock.tsx`, `LiveThreadPreviewSheet.tsx`, `LiveRtcMedia.tsx`) | **Full Parity** (Dictation in M3/M4; Live Call WebRTC in M4) | Reused `GoatLiveAudio` (`goat-native-controls`) + SwiftUI/Compose `LiveCallSheet` + native `WebRTC` / audio session + Rust speech/WS stream |
| **Thread Inspector Sheets (Queue, Queued Edit, Side Chat, Background Work, Child Agents, Board, Find in Conversation)** | `ThreadQueue`, `ThreadBackgroundWork`, `ThreadAgents`, `MobileBoardSheet.tsx`, `HistorySearchSheet.tsx`, `queued-run-edit.ts`, `answer-side-chat.ts` | **Full Parity** | Pure SwiftUI / Compose sheets over Rust `BoardProjectorHandle`, `CardIndexes`, `ComposerOutboxHandle`, and `ClientCoreEngine` |
| **Live Visuals (`live-html`, `chart-json`, `mermaid`, `html.render`, `McpApp`)** | `LiveVisualWebView.tsx`, `HtmlRenderWebView.tsx`, `NativeChartCard.tsx`, `McpAppWebView.tsx`, `ThreadMcpApp` (`McpAppFullscreenScreen.tsx`) | **Core MVP** (inline `live-html`/`chart-json`/`mermaid` via pooled WebView); **Full Parity** (`McpApp` fullscreen + LRU memory eviction) | **OS `WKWebView` (iOS) / `android.webkit.WebView` (Android)** via reused `FeedWebViewPool.swift` / `FeedWebViewPool.kt` with strict CSP + theme token bridge (`htmlRenderTheme.ts` ported to Rust/native) |

### 2.4 Code Review, Diffs, Files, Git, Pull Requests & Terminal

| Feature & Surfaces | RN Source & Routes | Tier | Native Strategy |
|---|---|---|---|
| **Native Code Diff & Inline Review Comments** | `ThreadReview`, `ThreadReviewComment` (`features/review/ReviewSheet.tsx`, `ReviewCommentComposerSheet.tsx`, `features/diffs/*`) | **Core MVP** (diff viewing); **Full Parity** (inline comment chips & review workflow) | Reused Expo-free `GoatReviewDiffCore` (`goat-review-diff`: 3,278L Swift / 2,741L Kotlin) + `GoatHighlightsCore` |
| **File Tree Browser & Source File Viewer** | `ThreadFiles`, `ThreadFile`, `ProjectFiles`, `NewTaskFiles`, `NewTaskFile` (`features/files/ThreadFilesRouteScreen.tsx`, `FileTreeBrowser.tsx`) | **Full Parity** | Pure SwiftUI / Compose tree + syntax-highlighted native code viewer (`GoatHighlightsCore`, dropping RN `goat-source-text` Fabric shim) |
| **Git Operations (Overview, Commit, Branches, Confirm)** | `GitOverview`, `GitCommit`, `GitBranches`, `GitConfirm` (`features/threads/git/*`) | **Full Parity** | Pure SwiftUI / Compose sheets over Rust host Git RPC |
| **Pull Requests (Full 12-Route Suite + Thread PR Sheet)** | `PullRequests`, `PullRequest`, `PullRequestGuideStop`, `PullRequestFile`, `PullRequestFiles`, `PullRequestReviewers`, `PullRequestLabels`, `PullRequestFilterSearch`, `PullRequestDiscussion`, `PullRequestInlineComment`, `PullRequestReview`, `PullRequestEdit`, `ThreadPullRequests` (13 routes) | **Full Parity** | Pure SwiftUI / Compose screens + reused `GoatReviewDiffCore` for PR file diffs |
| **Interactive PTY Terminal** | `ThreadTerminal` (`features/terminal/ThreadTerminalRouteScreen.tsx`, `NewTerminalSheet.tsx`, `TerminalComposeSheet.tsx`, `TerminalContextSheet.tsx`) | **Core MVP** (live terminal + key bar); **Full Parity** (multi-session sheets, predictive echo, wake recovery) | Reused Expo-free `GoatTerminalCore` (`goat-terminal`: 1,740L Swift / 2,104L Kotlin + `libghostty-vt` C/C++ binaries) |

### 2.5 Approvals, Bots, Notes, Artifacts, Media Studio, Previews & Settings

| Feature & Surfaces | RN Source & Routes | Tier | Native Strategy |
|---|---|---|---|
| **Approvals, Decisions & User Input Prompts** | Inline thread cards, `Decisions` (`DecisionsRouteScreen.tsx`), `SettingsDecisionInbox`, encrypted offline approval outbox | **Core MVP** (inline approve/deny); **Full Parity** (Decision Inbox + offline encrypted outbox via Rust `PenOutboxRegistry`) | Pure SwiftUI / Compose + Rust `PenOutboxRegistry` (`pen_outbox_ffi.rs`) |
| **Bot Management (Profile, Edit, Package, Files, Pool Brain, Routines, Active Waits)** | `features/goat-bot/*` (`MobileBotProfileSheet.tsx`, `MobileBotEditSheet.tsx`, `MobileBotPackageSheet.tsx`, `MobileBotFileViewer.tsx`, `pool/*`), `features/routines/*` | **Full Parity** | Pure SwiftUI / Compose over Rust bot/pool/routines RPC |
| **Notes & Live Markdown Editor** | `Notes`, `Note`, `NoteConflict`, `NoteStartWork` (`features/notes/*`, `live-editor/NoteLiveEditor.tsx`) | **Full Parity** | Pure SwiftUI / Compose list/conflict + **OS `WKWebView` / `WebView`** hosting the bundled CodeMirror 6 live editor (or native editor in follow-up) |
| **Artifacts Browser & Viewer** | `ArtifactViewer` (`features/artifacts/ArtifactViewerScreen.tsx`, `ArtifactsBrowser.tsx`) | **Full Parity** | Pure SwiftUI / Compose + `WKWebView`/`WebView` for HTML/SVG/Mermaid/ChartJSON artifacts |
| **Media Studio (Image/Media Generation)** | `MediaStudio` (`features/media-gen/MobileMediaStudioScreen.tsx`, `MobileMediaOptionsSheet.tsx`, `MobileMediaProvidersSheet.tsx`, `MobileMediaViewer.tsx`) | **Full Parity** | Pure SwiftUI / Compose + reused `GoatImageViewerController` |
| **Browser Live View & Phone/Device CUA Preview** | `ThreadBrowserPreview` (`features/browser/*`), `ThreadDevicePreview` (`features/devices/*`) | **Full Parity** | **OS `WKWebView` / `WebView`** + native input overlay (reusing `PreviewStreamWebView` / `DeviceStreamWebView` stream protocol via Rust) |
| **Tokens & Usage Dashboard** | `SettingsUsage`, `SettingsUsageAccount` (`features/usage/*`) | **Full Parity** | Pure SwiftUI (`Swift Charts`) / Compose (`Canvas`/Vico) over Rust usage ledger |
| **Settings Suite (All 41 Settings Routes), Host Appearance & `NotFound` Fallback** | 33 routes in `Stack.tsx` + 8 routes in `features/settings/goat-settings-screens.ts` (`Settings`, `SettingsEnvironments*`, `SettingsProviderAccounts`, `SettingsNotifications`, `SettingsThreads`, `SettingsAppearance` + `host-appearance-cache.ts`, `SettingsNavigation`, `SettingsProjectGrouping`/`Organization`, `SettingsLanguage`, `SettingsProjectOverview`, `SettingsKeyboard`, `SettingsMicrophone`, `SettingsFollowUp`, `SettingsScheduledTasks*` [5 routes], `SettingsClientStorage`, `SettingsDiagnostics`, `SettingsUsage*`, `SettingsAccount*`, `SettingsMemory` [`MemoryV2Screen.tsx`], `SettingsGoatBot`, `SettingsChannels`, `SettingsConnectors`, `SettingsHubNodes`, `SettingsDecisionInbox`, `SettingsAbout`, `SettingsLegal`, `SettingsOpenSourceLicenses*`) + `NotFound` (`Stack.tsx`) | **Core MVP** (`Settings`, `Environments`, `Appearance`, `ClientStorage`, `Diagnostics`, `Account`, `NotFound`); **Full Parity** (all 41 settings routes; `ComponentCatalog` & `features/showcase/` stay dev-only) | Pure SwiftUI `Form`/`List` & Compose Material 3 preference screens; all 102 release routes (including `NotFound`; 103 total with dev-only `ComponentCatalog`) verified against the manifest |

### 2.6 OS Integrations, Localization & Accessibility

| Integration | RN Implementation (`apps/mobile`) | Tier | Native Strategy |
|---|---|---|---|
| **Push Notifications (APNs / FCM / Pen Push) & Live Activities** | `features/agent-awareness/*`, `expo-notifications`, `expo-widgets` ActivityKit, `modules/goat-agent-notifications/` | **Core MVP** (APNs/FCM registration & tap routing); **Full Parity** (iOS ActivityKit Live Activities, Android ongoing agent notifications, dismiss sync, fatigue policy) | Native `UNUserNotificationCenter` + `ActivityKit` (iOS); `FirebaseMessagingService` + extracted `GoatAgentNotificationsCore` (Android); Rust `PenPairingService.register_push_device` |
| **Share Extension / Incoming Share** | `features/sharing/*`, `expo-sharing` (`si.goat.goat2.mobile.sharing`, `group.si.goat.goat2.mobile`, `*/*` Android intents) | **Full Parity** | Native iOS `ShareExtension` target (App Group handoff) + Android `ACTION_SEND`/`ACTION_SEND_MULTIPLE` intent receiver |
| **Home Screen & Lock Screen Widgets** | `src/widgets/SubscriptionUsage*.tsx`, `AgentActivity.tsx`, `modules/goat-widget-expiry/`, `modules/goat-subscription-widget/` | **Full Parity** | Native SwiftUI `WidgetKit` extension (replacing `expo-widgets`) + Jetpack `Glance` AppWidget + extracted `GoatWidgetExpiryCore` |
| **Apple Watch Companion** | `features/watch/*`, `modules/goat-watch-bridge/`, `plugins/withAppleWatchCompanion.cjs` | **Full Parity** (opt-in target) | Extracted `GoatWatchCore` (`WCSession`) + native watchOS target |
| **Quick Actions, Deep Links & Universal Links** | `features/shortcuts/*`, `src/lib/appLinking.ts`, `app.config.ts:265` (`goat2://`) | **Core MVP** (pairing + thread deep links); **Full Parity** (Quick Actions, OAuth/approval guards) | Native `UIApplicationShortcutItem` / `ShortcutManagerCompat`, `onOpenURL` / Android App Links, Rust link parser |
| **Android Self-Updater (Sideload APK)** | `features/updates/*`, `modules/goat-android-updater/`, `plugins/withAndroidSelfUpdate.cjs` | **Full Parity** (non-Play sideload builds only; Play AAB blocks `REQUEST_INSTALL_PACKAGES`) | Extracted `GoatAndroidUpdaterCore` (`888`L Kotlin) gated by Gradle build flavor (`sideload` vs `play`) |
| **Hardware Keyboard Shortcuts** | `features/keyboard/*`, `GoatKeyboardCommandsModule.*` | **Full Parity** | Native SwiftUI `.keyboardShortcut` / `UIKeyCommand` & Compose `onPreviewKeyEvent` |
| **Internationalization (9 Locales)** | `src/i18n/translations/{de,en,es,fr,ja,ko,pt-BR,ru,zh}.json` | **Core MVP** (`en` + catalog loader); **Full Parity** (all 9 locales compiled from the same JSON catalogs) | Build-time script generating `.xcstrings` / `Localizable.strings` (iOS) and `res/values-*/strings.xml` (Android) from canonical JSON catalogs |
| **Accessibility & Theming** | 2,502 a11y annotations across `src/`, Dynamic Type, Reduce Motion, GOAT palettes + Material You (`materialYouTheme.android.ts`) | **Core MVP** (dark/light + GOAT tokens + VoiceOver/TalkBack labels on core flows); **Full Parity** (all themes, Material You dynamic color, full a11y audit) | Native SwiftUI/UIKit Dynamic Type & VoiceOver + Compose Semantics, Material 3 dynamic color, zero hardcoded `#007AFF` (preserving `colorClassCoverage.test.ts` rules) |

---

## 3. Exact Rust Core & UniFFI Gap Table (M1 Slices)

### 3.1 What `crates/goat2-client-*` + `goat2-mobile-transport` Already Expose on `origin/goat2`

`crates/goat2-client-ffi` (`uniffi.toml`: Swift module `GoatClientCore`, Kotlin package `expo.modules.goatpenrs.core`, strictly synchronous `#[uniffi::export]` + foreign callback traits per `pen_transport_ffi.rs:8`) already exposes:

| Existing Rust Surface | Location | Already Exposed via UniFFI |
|---|---|---|
| **Stream Engine & Ingress** | `crates/goat2-client-ffi/src/{engine,raw_ingress,listener,records,types}.rs` | `ClientCoreEngine`, `ingest_batch`, `classify_and_ingest_raw`, `route_subscription`, `drain_changes`, `snapshot_window`, `ChangeListener`, `ActivityListener` |
| **Thread Feed Projector & Reducer** | `crates/goat2-client-ffi/src/row_batch_ffi.rs`, `crates/goat2-client-core/src/projection/{projector,reducer,row,queue}.rs` | `RowProjectorHandle`, `FeedReducerHandle`, `drain_into_store`, `refresh_cards`, `FfiFeedRow` |
| **Board & Fleet Projectors** | `crates/goat2-client-ffi/src/{board_ffi,fleet_ffi}.rs` | `BoardProjectorHandle`, `FleetProjectorHandle` |
| **Card & Follow Indexes** | `crates/goat2-client-ffi/src/indexes.rs`, `crates/goat2-client-core/src/indexes/` | `CardIndexes`, `record_cards`, `child_cards`, `followed_threads`, `drain_notifications` |
| **Frame Coalescing Batcher** | `crates/goat2-client-ffi/src/batcher_ffi.rs`, `crates/goat2-client-core/src/batcher.rs` | `FrameBatcherHandle` (`push_frame`, `flush_due`, `next_deadline_ms`) |
| **SQLite WAL Cache** | `crates/goat2-client-ffi/src/cache.rs`, `crates/goat2-client-cache/src/{cache,store,writer,connection}.rs` | `ConversationCache` (`load_scope`, `write`, `write_batch`, `will_resign_active`, `did_enter_background`, `did_become_active`, `shutdown`) |
| **Pen Transport, Z1 & Direct Hints** | `crates/goat2-client-ffi/src/{pen_transport_ffi,pen_direct_hints_ffi,zstd_bridge}.rs` | `PenTransportManager`, `PenSocketListener`, `PenDirectHintCache`, `client_ws_zstd_offer`, `decode_client_ws_zstd`, `offer_schema_binary` |
| **Pen Services (L2-A..L2-D)** | `crates/goat2-client-ffi/src/{pen_pairing_ffi,pen_http_media_ffi,pen_sleep_ffi,pen_outbox_ffi}.rs` | `PenPairingService`, `PenHttpMedia`, `pen_sleep_*`, `PenOutboxRegistry` |
| **Streaming Markdown Crate** | `crates/goat2-client-markdown/src/{stream,block,links,model}.rs`, `crates/goat2-client-markdown/src/inline/mod.rs` | **Exists in Rust, NOT yet exported via `goat2-client-ffi`** |

### 3.2 Remaining TS Logic Audit & Exact M1 UniFFI Gap Slices

Today, **~231k non-test TS lines** still own client orchestration outside Rust (`apps/mobile/src/connection` + `persistence` `21,887`L; `src/state` `21,306`L; `src/lib` `19,866`L; `packages/client-runtime/src` `103,914`L; `packages/goat2-client/src` `64,553`L). To guarantee **zero duplicated state machines** between SwiftUI and Compose, the following **8 non-overlapping M1 slices** move every remaining non-UI responsibility behind UniFFI in `crates/goat2-client-core` + `crates/goat2-client-cache` + `crates/goat2-client-ffi`:

| M1 Slice | TS Responsibilities Absorbed (Exact Sources) | New / Extended UniFFI Objects, Methods & Callbacks | Target Crate(s) |
|---|---|---|---|
| **M1-A: Connection Catalog, 1-Hop Governor, Lifecycle & Transport Orchestration** | `apps/mobile/src/connection/{catalog-store.ts, storage.ts, penMachines.ts, penPairing.ts, mobile-socket-governor.ts, one-hop-demand.ts, one-hop-demand-loop.ts, hubFailover.ts, directReRace.ts, transportNegotiation.ts, background-ergonomics.ts, app-state-wakeups.ts}`, `apps/mobile/src/state/{foreground-resume-coordinator.ts, reconnect-grace.ts, pullRefreshController.ts}` | **Foreign trait `SecretStoreBridge`** (`get_secret`, `set_secret`, `delete_secret` backed by iOS Keychain / Android EncryptedSharedPreferences).<br>**`ConnectionSupervisorHandle`**: `new(cache, secrets, transport, pairing, hints)`, `load_catalog() -> FfiCatalogSnapshot`, `register_machine(record)`, `remove_machine(env_id)`, `set_hub(env_id)`, `set_visible_surface(surface: FfiConnectionSurface)`, `set_app_lifecycle(phase)`, `note_network_changed(hints)`, `trigger_direct_rerace(env_id)`, `trigger_pull_refresh(scope)`, `subscribe_status(listener: Arc<dyn ConnectionStatusListener>)`.<br>Owns 2-socket cap (`MAX_ACTIVE_MOBILE_SOCKETS=2`), 1-hop demand, hub failover, foreground-resume & reconnect-grace coordination, backoff, and LAN/Tailscale/Pen route racing. | `goat2-client-core`, `goat2-client-ffi` |
| **M1-B: Host WS JSON-RPC Session, Auth/DPoP & Cloud Account Manager** | `packages/client-runtime/src/connection/`, `packages/client-runtime/src/rpc/`, `packages/client-runtime/src/authorization/`, `packages/client-runtime/src/goat2/`, `packages/client-runtime/src/relay/`, `apps/mobile/src/connection/{runtime.ts, platform.ts, cloud-session.ts, offlineRevocation.ts, revocation-wipe.ts}`, `apps/mobile/src/features/cloud/{mobileCloudSession.ts, dpop.ts, managedRelayTokenStore.ts, cloudAccountService.ts}` | **`HostRpcClientHandle`**: `request_json(env_id, method, params_json, timeout_ms, cb: Arc<dyn RpcCallback>)`, `subscribe_stream(env_id, topic, cursor, cb)`, `unsubscribe_stream(sub_id)`, `cancel_request(req_id)`.<br>**`CloudAuthManagerHandle`**: `load_session()`, `complete_apple_sign_in(...)`, `complete_oauth_callback(url)`, `mint_dpop_proof(method, url)`, `refresh_relay_tokens()`, `sign_out(wipe_local)`.<br>Handles `client_ws.zstd/1` (`Z1`) + `SchemaBinary` negotiation, WS 4401/revocation wipe, hello/capabilities handshake, and cursor-resumed resync automatically inside Rust. | `goat2-client-core`, `goat2-mobile-transport`, `goat2-client-ffi` |
| **M1-C: Unified Rust Shell Store & Legacy Cutover Importer (OPT-20 + OPT-1)** | `apps/mobile/src/persistence/{mobile-database.ts, hot-shell-store.ts, shell-cold-index.ts, mobile-preferences.ts, encrypted-offline-store.ts}`, `apps/mobile/src/connection/{environment-cache-store.ts, conversation-cache.ts, cursor-persistence.ts, thread-baseline-retention.ts}` | Extend `ConversationCache` (`crates/goat2-client-cache` schema v2 per **OPT-20** + **OPT-1 #6371** WAL quiescence):<br>Tables: `kv_entries (namespace, key, value, updated_at)`, `shell_cards (env_id, thread_id, kind, title, subtitle, sort_ts, json_blob)` + `shell_cards_fts` (FTS5), `persisted_cards` (`CardIndexes` snapshot), `outbox_entries`.<br>Methods: `kv_get/put/delete`, `upsert_shell_cards`, `query_shell_cards(filter: FfiShellQuery) -> Vec<FfiShellCard>`, `search_shell_cards_fts(query, limit)`, `prune_lru(max_bytes, max_threads, protected_keys)`, `import_legacy_rn_databases(hot_shell_db_path, client_db_path) -> FfiMigrationReport`. | `goat2-client-cache`, `goat2-client-ffi` |
| **M1-D: Workspace Shell, Bots Roster, Inbox, Fleet & Usage Projectors** | `apps/mobile/src/state/{shell.ts, threads.ts, fleet.ts, fleetUsage.ts, usage.ts, projects.ts, pull-requests.ts, presentation.ts, steadyShells.ts, thread-order.ts, project-grouping.logic.ts}`, `packages/client-runtime/src/state/`, `packages/client-runtime/src/goatBot/` | **`WorkspaceStoreHandle`**: `subscribe_shell(listener: Arc<dyn ShellPatchListener>)`, `bots_roster(query) -> FfiBotRosterSnapshot` (directly matches `GoatBotRosterView`'s JSON/typed payload!), `threads_list(filter) -> Vec<FfiThreadCard>`, `inbox_items() -> Vec<FfiInboxItem>`, `fleet_summary() -> FfiFleetSnapshot`, `usage_summary(scope) -> FfiUsageSnapshot`, `projects_list(env_id) -> Vec<FfiProjectSummary>`, `archive_thread` / `snooze_thread` / `pin_thread` / `mark_read`. | `goat2-client-core`, `goat2-client-ffi` |
| **M1-E: Thread Activity Projection, Composer Drafts, Memory Pressure & Outbox Delivery Engine (OPT-7)** | `apps/mobile/src/lib/threadActivity.ts` (`2,035`L), `apps/mobile/src/lib/memoryWarningEviction.ts`, `apps/mobile/src/state/use-composer-drafts.ts` (`2,153`L), `apps/mobile/src/state/threadOutboxDelivery.ts` (`1,050`L), `apps/mobile/src/state/threadOutboxDeliverySupport.ts` (`753`L), `apps/mobile/src/state/{thread-outbox-manager.ts, thread-outbox-model.ts, queued-run-edit.ts, pending-thread-creation.ts, penOfflineOutbox.ts, encrypted-approval-outbox.ts, use-selected-thread-requests.ts, answer-side-chat.ts}` | **OPT-7 (#6391)** in `ClientCoreEngine`: 48 ms delta coalescer + 250 ms offscreen backpressure.<br>**`ThreadSessionHandle`** (per open conversation): binds `ClientCoreEngine` + `RowProjectorHandle` + `FeedReducerHandle` + `CardIndexes` + `trim_on_memory_warning()` so native `GoatThreadFeedView` pulls `FfiRowBatch` directly without JS mediation.<br>**`ComposerOutboxHandle`**: `load_draft(key)`, `update_draft(key, patch)`, `send_message(key, opts) -> FfiOutboxReceipt`, `retry_message(id)`, `edit_queued(id, text)`, `cancel_run(thread_id)`, `answer_request(req_id, decision)`, `sync_offline_approvals(env_id)` (integrating `PenOutboxRegistry` + tombstone floor). | `goat2-client-core`, `goat2-client-ffi` |
| **M1-F: Zero-Copy Media Pipeline & Streaming Markdown FFI (OPT-15)** | `apps/mobile/src/connection/penHttpTunnel.ts` (`1,976`L), `apps/mobile/src/lib/markdownDocument.ts` (`1,364`L), `apps/mobile/src/lib/{attachmentUpload.ts, attachmentDownload.ts, composerImages.ts, composerAttachmentUploadQueue.ts, markdownLinks.ts}`, `crates/goat2-client-markdown` | **OPT-15 (#6392)** on `PenHttpMedia`: `fetch_to_file_spill(req, dest_dir, progress_cb)`, `upload_file_stream(req, file_path, progress_cb: Arc<dyn TransferProgressListener>)`, `local_media_proxy_url(env_id, media_ref)`.<br>**`MarkdownEngineHandle`** (exposing `crates/goat2-client-markdown`): `parse_markdown(text) -> Vec<FfiMarkdownBlock>`, `create_stream() -> Arc<MarkdownStreamHandle>` (`append`, `finish`), `classify_link(href) -> FfiLinkTarget`. Eliminates duplicated Swift/Kotlin regex markdown parsers over time while staying compatible with `FeedMarkdownView`. | `goat2-client-ffi`, `goat2-client-markdown`, `goat2-mobile-transport` |
| **M1-G: Feature Domain Controllers (Git, PRs, Files, Terminal, Notes, Memory, Media Studio, Live View)** | `apps/mobile/src/state/{git.ts, use-selected-thread-git-actions.ts, pull-requests.ts, filesystem.ts, terminal.ts, terminalWakeRecovery.ts, memory.ts, mediaActions.ts, preview.ts, mcpApps.ts}`, `features/{notes/rpc/*, browser/liveView*.ts, settings/SettingsScheduledTasks*}` | Thin typed command/query facades over `HostRpcClientHandle`:<br>- `GitControllerHandle` (status, diff hunks, commit, branches, checkout)<br>- `PullRequestControllerHandle` (list, saved views, detail, diff, review/comment/merge)<br>- `FileSystemControllerHandle` (tree, read, zip inspect, search)<br>- `TerminalSessionHandle` (attach PTY stream over Pen WS, resize, input, wake recovery, predictive echo state)<br>- `FeatureRpcHandle` (notes CRUD + conflict state, artifacts CRUD, memory v2 search/edit/undo, scheduled tasks/routines, media-gen jobs, browser/device CUA control queue). | `goat2-client-core`, `goat2-client-ffi` |
| **M1-H: Push/Notifications Policy, Deep Links, Preferences & Diagnostics** | `apps/mobile/src/features/agent-awareness/{penPushRegistration.ts, notificationFatiguePolicy.ts, notificationDismissSync.ts, phoneAlerts.ts, liveActivityIntervals.ts}`, `apps/mobile/src/lib/{appLinking.ts, htmlRenderTheme.ts, startupMetrics.ts}` | **`NotificationCoordinatorHandle`**: `register_push_token(platform, token, env_ids)`, `evaluate_incoming_push(payload_json) -> FfiNotificationAction`, `sync_dismiss(event_id)`, `live_activity_payload(state) -> FfiLiveActivityState`.<br>**`DeepLinkRouter`**: `parse_app_link(url) -> FfiAppRoute` (enforcing blocked external approval deep-link security rules from `appLinking.ts:11-24`).<br>**`PreferencesStoreHandle`** & **`DiagnosticsHandle`** (structured redaction-safe diagnostic bundle export). | `goat2-client-core`, `goat2-client-ffi` |

**UniFFI Threading & Memory Invariant**: Every new `#[uniffi::export]` method MUST remain synchronous (spawning async work onto the crate's internal Tokio runtime and invoking foreign listener traits on completion), avoiding UniFFI async future bridges and matching `crates/goat2-client-ffi/src/pen_transport_ffi.rs:8`. All foreign listeners MUST be held via weak references on the Swift/Kotlin side (**OPT-1 #6371**) and explicitly unregistered on view/lifecycle teardown.

---

## 4. Expo-Free Native Module Reuse Map (`apps/mobile/modules/*`)

Exact production vs. test vs. Expo/RN bridge line audit across all **14 modules** in `apps/mobile/modules/` on `origin/goat2` (`5ff904673`):

| Module (`apps/mobile/modules/`) | Swift Prod (Pure / ExpoView / ModGlue) | Kotlin Prod (Pure / ExpoView / ModGlue) | C / H / .inc & ObjC++ / C++ | Native Unit Tests (Sw / Kt) | Reuse Verdict & Shared Target |
|---|---:|---:|---:|---:|---|
| **`goat-thread-feed`** | `4,228` / `975` / `101` (`5,304`) | `3,759` / `893` / `82` (`4,734`) | `0` | `1,405` / `2,161` | **EXTRACT → `GoatThreadFeedCore`** (SPM + Gradle). Sever single `import ReactNativeEnrichedMarkdown` (`FeedMath.swift:3`) via `MathRasterizer` protocol; convert `GoatThreadFeedView` from `ExpoView` to `UIView`/`FrameLayout` + closures. |
| **`goat-review-diff`** | `169` / `2,984` / `125` (`3,278`) | `819` / `1,821` / `101` (`2,741`) | `0` | `317` / `1,154` | **EXTRACT → `GoatReviewDiffCore`** (SPM + Gradle). Pull 95% of `GoatReviewDiffView` (CoreText/Canvas diff renderer, hit-testing, viewport density) into plain `UIView`/`View`; leave 100L ExpoView shell in `apps/mobile/modules/`. |
| **`goat-composer-editor`** | `0` / `1,475` / `138` (`1,613`) | `162` / `1,350` / `169` (`1,681`) | `0` | `354` / `838` | **EXTRACT → `GoatComposerEditorCore`** (SPM + Gradle). Convert `GoatComposerEditorView` (`UITextView`/IME + inline context chips) to plain `UIView`/`LinearLayout` + delegate callbacks. |
| **`goat-terminal`** | `652` / `1,013` / `75` (`1,740`) | `1,425` / `596` / `83` (`2,104`) | `2,580` C/H + `520` C++ (+ `GhosttyKit.xcframework` / `.so`) | `0` / `782` | **EXTRACT → `GoatTerminalCore`** (SPM + Gradle). Package `libghostty-vt` binary target + `TerminalCanvasView` / `GoatTerminalView` core without `ExpoView`. Keep `-keep class ...GhosttyBridge` ProGuard rule (`app.config.ts:455`). |
| **`goat-bot-roster`** | `937` / `458` / `15` (`1,410`) | `999` / `541` / `15` (`1,555`) | `0` | `493` / `386` | **EXTRACT → `GoatBotRosterCore`** (SPM + Gradle). Already 65% pure; lift `GoatBotRosterView` out of `ExpoView` into plain `UIView`/`RecyclerView` host. |
| **`goat-highlights`** | `0` / `0` / `29` (`29`) | `0` / `0` / `37` (`37`) | `116,916` C/H/.inc | `0` / `0` | **EXTRACT → `CGoatHighlights` / `goat-highlights-core`** (SPM C target + Gradle CMake/JNI). 99.9% pure C (`goat_highlights.c` + vendored wasm2c). Keep `-keep class ...HighlightsNative` ProGuard rule (`app.config.ts:456`). |
| **`goat-pen-rs`** | `2,420` / `0` / `1,093` (`3,513`) | `1,928` / `0` / `1,233` (`3,161`) | `0` (+ `GoatClientCoreFFI.xcframework` / `libgoat2_client_ffi.so`) | `1,177` / `234` | **EXTRACT → `GoatPenCore`** (SPM + Gradle). Move XCFramework, JNA `.so`, UniFFI bindings (`GoatClientCore.swift` / `goat_client_core.kt`), `GoatConversationCacheHost`, `GoatPenTransportBridge`, `GoatPenPairingBridge`, `GoatClientCoreBridge`, `GoatBoardBridge`, `GoatFeedReducerBridge`, `GoatPenFramePipeline`, `GoatPenRustHintProvider`. Only `GoatPenRsModule` / `GoatConversationCacheModule` stay Expo. |
| **`goat-native-controls`** | `2,825` / `1,321` / `1,429` (`5,575`) | `1,459` / `0` / `2,084` (`3,543`) | `0` | `445` / `1,810` | **SPLIT**:<br>**Extract → `GoatPlatformCore`** (SPM + Gradle): `NativeSuspension` **+ Expo-free `GoatSuspensionDriver`** (replaces the `UIApplicationDelegate` + `NotificationCenter` + 5s `beginBackgroundTask` lifecycle driver currently split across `GoatBackgroundGraceSubscriber.swift:8-48` and `GoatBackgroundQuiesceModule.swift:48-65` — **mandatory on iOS to prevent `0xdead10cc`**), `NativeFrameIngress`, `InboundBatcher`, `PenDirectHintOwnership`, `PenLANDiscovery`/`PenLanDiscovery`, `PenNetworkPath`, `PenTailnet`, `PenShell`, `ApprovalSigningKeys` + `Ed25519`, `GoatImageViewerController`, `GoatNativeFilePresentation`, `GoatNativeVideoPresentation`, `GoatCameraCapture`, `GoatLiveAudio`, `GoatSidebarTabBarView`, `GoatFoldPosture`, `SecureWindowFlag`, `BackgroundQuiesce`, `ConsumedClipboard`. Note: mixed files (`GoatApprovalSigningModule.kt`, `GoatLiveAudioModule.*`, `GoatCameraCaptureModule.swift`, `GoatFoldPostureModule.kt`, `GoatKeyboardCommandsModule.*`, `GoatBackgroundQuiesceModule.swift`) require extracting their pure service class before wrapping with `ModuleDefinition`.<br>**Retire with RN**: Expo wrapper shells (`ExpoAppDelegateSubscriber` / `ModuleDefinition` adapters) and RN-only view/touch shims (`GoatMenuDismissTouchGate`, `GoatLayoutMetricsView`, `GoatScrollEdgeBleedView`, `GoatFrostedCutoutView`, `GoatWorkspaceOrientationSubscriber`, `GoatSegmentedControlView`, `GoatNativePresentation`). |
| **`goat-agent-notifications`** | `0` | `548` / `0` / `80` (`628`) | `0` | `0` / `663` | **EXTRACT → `goat-agent-notifications-core`** (Gradle). Remove `expo-notifications` dependency (`build.gradle:21`, `AgentNotifications.kt:19`) by injecting FCM/NotificationManager via plain Kotlin interface. |
| **`goat-android-updater`** | `0` | `751` / `0` / `137` (`888`) | `0` | `0` / `624` | **EXTRACT → `goat-android-updater-core`** (Gradle, sideload flavor only). `84.6%` already pure Kotlin (`AbiSelector`, `ApkDownloadManager`, `ApkInstaller`, `ApkSignatureVerifier`, `Sha256Verifier`). |
| **`goat-widget-expiry`** | `0` | `143` / `0` / `49` (`192`) | `0` | `0` / `58` | **EXTRACT → `goat-widget-expiry-core`** (Gradle). `WidgetExpiryReceiver` + `WidgetPresenceGate` are pure Android `BroadcastReceiver`/AlarmManager code. |
| **`goat-watch-bridge`** | `0` / `0` / `313` (`313`) | `0` | `0` | `0` / `0` | **EXTRACT → `GoatWatchCore`** (SPM). Separate `WCSession` coordinator from `ModuleDefinition` wrapper. |
| **`goat-source-text`** | `0` | `0` | `119` H + `561` ObjC++/C++ | `0` / `0` | **RETIRE WITH RN**. RN Fabric-specific `<Text>` workaround (`React-FabricComponents`); native SwiftUI/UIKit (`UITextView`) and Compose (`SelectionContainer`) render selectable monospace directly. |
| **`goat-subscription-widget`** | `0` | `0` | `0` (`7`L XML) | `0` / `0` | **RETIRE WITH RN**. Only 2 XML `bools.xml` files for `expo-widgets`; native Jetpack Glance handles API gating directly. |
| **TOTAL (14 modules)** | **`11,231` / `8,226` / `3,318` (`22,775`)** | **`11,993` / `5,201` / `4,070` (`21,264`)** | **`119,615` C/H + `1,081` ObjC++/C++** | **`4,191` / `8,710`** | **~90% of production Swift/Kotlin/C code is reusable without duplication.** |

*(Note: Kotlin `ModGlue` above reflects exact `import expo.modules.kotlin|expo.modules.core|com.facebook.react` usage; files that only import sibling `expo.modules.goat*` packages are counted in `Pure`.)*

### 4.1 Zero-Duplication Dual-Consumption Architecture (While RN Lives)

To ensure **zero copy-pasted Swift/Kotlin/C files** during `M2`–`M4`:
1. **iOS (`native/ios/Packages/GoatMobileKit/Package.swift`)**:
   - Single local SwiftPM package defining strict-DAG targets:
     - `CGoatHighlights` (C target)
     - `GhosttyKit` (binary XCFramework target)
     - `GoatClientCoreFFI` (binary XCFramework target) → `GoatClientCore` (generated UniFFI Swift)
     - `GoatPlatformCore` (suspension, biometrics, LAN/tailnet, audio, media viewers, sidebar tab bar)
     - `GoatThreadFeedCore` (depends on `CGoatHighlights`, `GoatPlatformCore`, optional injected `MathRasterizer`)
     - `GoatReviewDiffCore` (depends on `CGoatHighlights`)
     - `GoatComposerEditorCore`, `GoatBotRosterCore`, `GoatTerminalCore` (depends on `GhosttyKit`), `GoatWatchCore`
     - `GoatPenCore` (depends on `GoatClientCore`, `GoatPlatformCore`, `GoatThreadFeedCore`)
   - **RN Coexistence**: Each `apps/mobile/modules/*/*.podspec` points its `source_files` (or local Podspec subspec) directly at `native/ios/Packages/GoatMobileKit/Sources/<Target>/` and keeps only the thin `ExpoView` / `ModuleDefinition` file inside `apps/mobile/modules/<mod>/ios/`. `apps/mobile-ios` imports `GoatMobileKit` directly via SwiftPM (zero CocoaPods, zero Expo!).
2. **Android (`native/android/libs/*`)**:
   - Standard Android Gradle library modules (`:goat-platform-core`, `:goat-highlights-core`, `:goat-thread-feed-core`, `:goat-review-diff-core`, `:goat-composer-editor-core`, `:goat-bot-roster-core`, `:goat-terminal-core`, `:goat-pen-core`, `:goat-agent-notifications-core`, `:goat-android-updater-core`, `:goat-widget-expiry-core`) using package namespace `si.goat.mobile.*` for pure Kotlin classes.
   - **JNI Symbol & ProGuard Continuity Rule**: `goat_terminal_jni.cpp:205-380` exports `Java_expo_modules_goatterminal_GhosttyBridge_*` and `goat_highlights_jni.c:11-33` exports `Java_expo_modules_goathighlights_HighlightsNative_*` (pinned by `-keep` rules in `apps/mobile/app.config.ts:455-456`), while `crates/goat2-client-ffi/uniffi.toml:8` generates Kotlin package `expo.modules.goatpenrs.core`. During RN coexistence (`M2`–`M4`), keep `GhosttyBridge`, `HighlightsNative`, and UniFFI bindings in their existing package names (and copy the `-keep` rules into `apps/mobile-android/app/proguard-rules.pro`) so zero JNI/ABI churn occurs; optionally rename all three atomically at M5.
   - **RN Coexistence**: An Expo config plugin wires `native/android/libs/*` into the prebuild-generated `settings.gradle` as project dependencies of the thin `apps/mobile/modules/*` Expo wrappers. `apps/mobile-android/settings.gradle` includes the exact same `native/android/libs/*` modules directly (zero React Native, zero Expo!).

---

## 5. Zero-Overlap Parallel Slice Roadmap (`M1`..`M5`)

Every slice below owns a **strictly disjoint set of paths** so Linux (`cc-*`) and macOS lanes can execute in parallel with zero merge conflicts.

### 5.1 Dependency Graph

```mermaid
flowchart LR
  M0A["M0-A: Architecture & FFI Gap RFC (this doc)"]
  M10["M1-0: Rust Root & Manifest Scaffold"]
  M1A["M1-A: Catalog & Governor FFI"]
  M1B["M1-B: RPC & Cloud Auth FFI"]
  M1C["M1-C: OPT-20 Shell Store & Importer"]
  M1D["M1-D: Shell/Bots/Inbox/Usage Projectors"]
  M1E["M1-E: Thread Activity, Drafts & Outbox (OPT-7)"]
  M1F["M1-F: Media Spill & Markdown FFI (OPT-15)"]
  M1G1["M1-G1: MVP Diff/Git Read & Terminal FFI"]
  M1G2["M1-G2: Parity PR/Files/Notes/Memory/LiveView FFI"]
  M1H1["M1-H1: MVP DeepLinks, PushReg & Prefs FFI"]
  M1H2["M1-H2: Parity Fatigue/Dismiss & LiveActivity FFI"]
  M1INT["M1-INT: Serial Binding Regen & XCFramework/JNI Gate"]

  M2A["M2-A: Extract Shared iOS SPM & Android Gradle Libs"]
  M2B["M2-B: apps/mobile-ios Scaffold (si.goat.goat2.native)"]
  M2C["M2-C: apps/mobile-android Scaffold (si.goat.goat2.native)"]

  M3A["M3-A: iOS Core 4-Screen MVP"]
  M3B["M3-B: Android Core 4-Screen MVP"]

  M4A["M4-A..E: Full Parity (iOS + Android)"]
  M4INT["M4-INT: Global 102-Route Parity Gate"]
  M5["M5: Cutover to si.goat.goat2.mobile & RN Deletion"]

  M0A --> M10 & M2A
  M10 --> M1A & M1B & M1C & M1F
  M1A & M1B & M1C --> M1D & M1E & M1G1 & M1H1
  M1G1 --> M1G2
  M1H1 --> M1H2
  M1D & M1E & M1F & M1G1 & M1H1 --> M1INT
  M2A --> M2B & M2C
  M1INT & M2B --> M3A
  M1INT & M2C --> M3B
  M3A & M3B & M1G2 & M1H2 --> M4A --> M4INT --> M5
```

### 5.2 Parallelizable Lane Matrix

| Milestone / Lane | Host / Platform | Strict Owned Paths (Zero Overlap) | Depends On | Verification Gate (Fresh Run Required) |
|---|---|---|---|---|
| **M1-0** (Shared Rust Roots, Parent Modules, Manifests & Lockfile) | Linux (`cc-*`, serial coordinator) | `Cargo.toml`, `Cargo.lock`, `crates/goat2-client-core/{Cargo.toml,src/lib.rs,src/domains/mod.rs}`, `crates/goat2-client-cache/{Cargo.toml,src/lib.rs,src/store.rs}` (schema-hook & sibling-store seam), `crates/goat2-client-ffi/{Cargo.toml,src/lib.rs}` (pre-registers every `M1-A..H2` submodule and external crate dep so parallel worker lanes touch ZERO shared roots, parent `mod.rs` files, or manifests) | `M0-A` | `cargo check -p goat2-client-core -p goat2-client-cache -p goat2-client-ffi` |
| **M1-A** (Catalog, Governor & Route Racing FFI) | Linux (`cc-*`) | `crates/goat2-client-core/src/supervisor/**`, `crates/goat2-client-ffi/src/supervisor_ffi.rs`, `crates/goat2-client-ffi/tests/supervisor_ffi.rs` | `M1-0` | `cargo test -p goat2-client-core -p goat2-client-ffi --test supervisor_ffi`; 2-socket cap & hub failover property tests |
| **M1-B** (Host WS JSON-RPC & Cloud Auth FFI) | Linux (`cc-*`) | `crates/goat2-client-core/src/rpc/**`, `crates/goat2-client-core/src/cloud_auth/**`, `crates/goat2-client-ffi/src/{rpc_ffi,cloud_auth_ffi}.rs` | `M1-0` | `cargo test -p goat2-client-core -p goat2-client-ffi`; Z1/SchemaBinary interop + WS 4401 revocation wipe tests |
| **M1-C** (OPT-20 Unified Rust Shell Store & Legacy RN DB Importer) | Linux (`cc-*`) | `crates/goat2-client-cache/src/{kv,shell_cards,fts,legacy_import}.rs`, `crates/goat2-client-ffi/src/cache_shell_ffi.rs`, `crates/goat2-client-cache/tests/legacy_import.rs` | `M1-0` (sync with OPT-1 #6371 & OPT-20) | `cargo test -p goat2-client-cache`; 50-cycle suspension lock test (`open_connection_count == 0`); fixture import of `goat-hot-shell.db` + `goat-client.db` + drafts/PR-drafts/outbox/bot-outbox/triage/share files + v1 rollback safety test |
| **M1-D** (Shell, Bots Roster, Inbox, Fleet & Usage Projectors) | Linux (`cc-*`) | `crates/goat2-client-core/src/workspace/**`, `crates/goat2-client-ffi/src/workspace_ffi.rs` | `M1-A`, `M1-B`, `M1-C` | `cargo test -p goat2-client-core -p goat2-client-ffi`; golden parity vs RN `shell.ts` / `BotRoster` JSON fixtures |
| **M1-E** (Thread Activity, Composer Drafts & Outbox Delivery) | Linux (`cc-*`) | `crates/goat2-client-core/src/{activity,composer,outbox_delivery}/**`, `crates/goat2-client-ffi/src/{thread_session_ffi,composer_outbox_ffi}.rs` | `M1-B`, `M1-C` (sync with OPT-7 #6391) | `cargo test -p goat2-client-core -p goat2-client-ffi`; 48ms coalescing + 250ms offscreen backpressure + offline approval outbox tombstone tests |
| **M1-F** (OPT-15 Media Spill & Streaming Markdown FFI) | Linux (`cc-*`) | `crates/goat2-client-ffi/src/markdown_ffi.rs`, `crates/goat2-client-ffi/src/pen_http_media_ffi.rs`, `crates/goat2-client-ffi/src/pen_http_media_ffi/**` (spill/progress extensions) | `M1-0` (sync with OPT-15 #6392) | `cargo test -p goat2-client-markdown -p goat2-client-ffi`; streaming upload progress + zero-copy file spill tests |
| **M1-G1** (MVP Domains: Diff/Git Read & Terminal PTY Session FFI) | Linux (`cc-*`) | `crates/goat2-client-core/src/domains/{diff_read,terminal}/**`, `crates/goat2-client-ffi/src/domains_mvp_ffi.rs` | `M1-B`, `M1-C` | `cargo test -p goat2-client-core -p goat2-client-ffi`; PTY attach/resize/wake-recovery + diff hunk tests |
| **M1-G2** (Parity Domains: PRs, Files, Git Writes, Notes, Memory, Media Studio, Live View) | Linux (`cc-*`) | `crates/goat2-client-core/src/domains/{prs,files,git_write,notes,memory,media_studio,live_view}/**`, `crates/goat2-client-ffi/src/domains_parity_ffi.rs` | `M1-G1` | `cargo test -p goat2-client-core -p goat2-client-ffi` |
| **M1-H1** (MVP Deep Links, Push Registration, Preferences & Diagnostics FFI) | Linux (`cc-*`) | `crates/goat2-client-core/src/{links,preferences,diagnostics}/**`, `crates/goat2-client-ffi/src/core_platform_ffi.rs` *(uses dedicated preview relay APNs config per Section 1.1; optional shared-relay multi-topic wire PR would separately own `crates/goat2-mobile-transport/src/svc/push.rs` + `pen/internal/relayserver/{push_http.go,push.go,push_provider.go,push_apns.go}` + Go tests)* | `M1-B`, `M1-C` | `cargo test -p goat2-client-core -p goat2-client-ffi`; blocked approval deep-link negative tests + push registration + secret redaction tests |
| **M1-H2** (Parity Notification Policy, Dismiss Sync & Live Activity Payloads) | Linux (`cc-*`) | `crates/goat2-client-core/src/notifications/**`, `crates/goat2-client-ffi/src/notifications_ffi.rs` | `M1-H1` | `cargo test -p goat2-client-core -p goat2-client-ffi`; fatigue policy & dismiss-sync tests |
| **M1-INT** (Serial Binding Regen, Parent Wiring, Artifact Build & Integration Gate) | Linux + macOS (serial coordinator) | Shared root/manifest/lockfile integration updates (`Cargo.lock`, `crates/goat2-client-*/src/lib.rs`), generated UniFFI Swift/Kotlin bindings + `GoatClientCoreFFI.xcframework` + 16KB-aligned `libgoat2_client_ffi.so` + workspace integration tests | `M1-A..F`, `M1-G1`, `M1-H1` (re-run after `M1-G2`/`M1-H2`) | `apps/mobile/modules/goat-pen-rs/scripts/generate-bindings.sh --check`; `cargo test -p goat2-client-core -p goat2-client-cache -p goat2-client-ffi`; `build-goat-pen-rs.sh` iOS & Android artifact verification |
| **M2-A** (Extract Shared Expo-Free SwiftPM + Gradle Libs) | macOS (iOS) + Linux (Android) | `native/ios/Packages/GoatMobileKit/**`, `native/android/libs/**`, thin adapter edits in `apps/mobile/modules/**` | `M0-A` | `swift test` in `GoatMobileKit`; `./gradlew testDebugUnitTest` across all `native/android/libs/*`; RN `apps/mobile` build & unit tests stay 100% green |
| **M2-B** (`apps/mobile-ios` Standalone Scaffold + Preview Signing) | macOS | `apps/mobile-ios/**` (XcodeGen/SwiftPM project, `si.goat.goat2.native` + `.dev` schemes, `GoatSuspensionDriver`, `whenProtectedDataAvailable` gate, `LegacyExpoSecureStoreReader`, `GoatPenCore` bootstrap, CI workflow) | `M2-A` | `xcodebuild build-for-testing` (iOS Simulator + device archive); Swift unit tests for `LegacyExpoSecureStoreReader` & `GoatSuspensionDriver`; boots cleanly on iOS Simulator |
| **M2-C** (`apps/mobile-android` Standalone Scaffold + Preview Signing) | Linux (`cc-*`) | `apps/mobile-android/**` (Gradle Kotlin DSL + Compose BOM + Material 3, `si.goat.goat2.native` + `.dev` flavors, `backup_rules.xml`/`data_extraction_rules.xml`, `LegacyExpoSecureStoreMigrator`, ProGuard JNI rules, `GoatPenCore` bootstrap, CI workflow) | `M2-A` | `./gradlew :app:testDebugUnitTest :app:assembleRelease`; Robolectric tests for `LegacyExpoSecureStoreMigrator` (suffixed + legacy unsuffixed AES-GCM aliases) |
| **M3-A** (iOS Core 4-Screen MVP: Preview Benchmark Build) | macOS | `apps/mobile-ios/Sources/Features/{Pairing,Workspace,Thread,Diff,Terminal,SettingsCore}/**` | `M1-INT`, `M2-B` | Simulator E2E paired to live GOAT host: pair → Bots/Threads → stream thread + send message + attachment → diff + terminal → TestFlight `si.goat.goat2.native` benchmark (cold start, RAM, 120Hz FPS vs RN) |
| **M3-B** (Android Core 4-Screen MVP: Preview Benchmark Build) | Linux (`cc-*`) | `apps/mobile-android/app/src/main/java/si/goat/mobile/features/{pairing,workspace,thread,diff,terminal,settingscore}/**` | `M1-INT`, `M2-C` | Compose UI + instrumented emulator E2E paired to live GOAT host + Android Internal Beta `si.goat.goat2.native` benchmark (cold start, PSS RAM, jank frames vs RN) |
| **M4-A** (Parity: Pull Requests, Git, Files, Diff Comments) | macOS (iOS) / Linux (Android) | `apps/mobile-{ios,android}/.../features/{pullrequests,git,files,review}/**` | `M3-A/B`, `M1-G2` (+ `M1-INT`) | All 13 PR routes, 4 Git sheets, 5 File routes, and inline review comment chips pass E2E |
| **M4-B** (Parity: Inbox, Decisions, QR Biometric Approval, Fleet, Bots Mgmt, Routines) | macOS / Linux | `apps/mobile-{ios,android}/.../features/{inbox,decisions,qrapproval,fleet,bots,routines}/**` | `M3-A/B`, `M1-G2`, `M1-H2` (+ `M1-INT`) | Biometric signing test + offline approval outbox wipe/tombstone negative test |
| **M4-C** (Parity: Notes, Artifacts, Media Studio, Browser/Device Live View, Usage, All 41 Settings Routes) | macOS / Linux | `apps/mobile-{ios,android}/.../features/{notes,artifacts,mediastudio,liveview,usage,settings}/**` | `M3-A/B`, `M1-G2` (+ `M1-INT`) | All owned Notes/Artifacts/Media/LiveView/Usage and 41 Settings routes pass targeted UI & E2E suites |
| **M4-D** (Parity: Voice Dictation & Live Call / MuseDock) | macOS / Linux | `apps/mobile-{ios,android}/.../features/voice/**` | `M3-A/B`, `M1-G2` (+ `M1-INT`) | Audio session + dictation + Live Call end-to-end smoke |
| **M4-E** (Parity: Push/Live Activities, Share Ext, Widgets, Watch, Updater, i18n 9 locales, A11y) | macOS / Linux | `apps/mobile-ios/Extensions/**`, `apps/mobile-android/{widgets,share,updater}/**`, `native/i18n/**` | `M3-A/B`, `M1-H2` (+ `M1-INT`) | WidgetKit/Glance snapshots, Share Extension handoff, APNs/FCM + Live Activity delivery, 9-locale string completeness + color/a11y lint gates |
| **M4-INT** (Global 102-Route Parity & Integration Gate) | macOS + Linux (serial coordinator) | Route registration tables + `nativeRouteParityTest` across `apps/mobile-ios` & `apps/mobile-android` | `M4-A`, `M4-B`, `M4-C`, `M4-D`, `M4-E` | Automated global parity gate verifies all 102 release routes (including `NotFound`; 103 total with dev-only `ComponentCatalog`), all 4 tabs, and all OS extensions on both iOS and Android |
| **M5** (Cutover to `si.goat.goat2.mobile`, Upgrade Proof & RN Deletion) | macOS + Linux + Release Coordinator | Production bundle/package switch in `apps/mobile-{ios,android}`, `packages/goat2-client/src/shared/mobileAppIdentity.ts`, CI/release workflows, then deletion of `apps/mobile/**` & RN-only modules (`goat-source-text`, `goat-subscription-widget`, RN shims) | `M4-INT` 100% green + soak sign-off | In-place upgrade test from production RN `si.goat.goat2.mobile` → Native `si.goat.goat2.mobile` on both physical iPhone & physical Android (zero re-pair, zero data loss, idempotent cleanup cut-point tests verified); full cross-platform CI green after RN removal |

---

## 6. Key Risks & Mitigations

1. **Silent Credential / Metadata / Draft Loss & Rollback Replay Trap at M5 Cutover**: Mitigated by Section 1's full contract—migrating `expo-secure-store` Keychain/Android `SharedPreferences("SecureStore")` (including legacy unsuffixed AndroidKeyStore aliases & iOS `whenProtectedDataAvailable` gate), `goat-hot-shell.db`'s `goat.catalog.metadata.v2` + active crash latches, `goat-client.db`'s `client_preferences`/`note_outbox`, `Documents` drafts/PR-drafts/rebased-attachments (`composerAttachmentFiles.ts:102-125`)/outboxes/bot-reply-owners/triage/share files, and pre-ingest App Group `expo-sharing` `UserDefaults`/files, while preserving `ApprovalSigningKeys` and `offline-outbox` tombstones verbatim. Because a Rust SQLite commit cannot atomically delete OS files or clear `UserDefaults`/Keychain, migration uses a persisted cleanup manifest (`importing` → `imported_pending_cleanup` → `complete`) resumed idempotently before any outbox dispatch, backed by cut-point crash tests. Schema-v2 rollback is restricted strictly to RN builds compiled with OPT-20 schema v2 (pre-OPT-20 v1 installs use sibling `shell-store.sqlite`), and post-mutation downgrade is an explicit one-way boundary.
2. **iOS `0xdead10cc` Suspension Crash**: Mitigated by extracting `GoatSuspensionDriver` (`UIApplicationDelegate` + `NotificationCenter` + 5s `beginBackgroundTask` driving `NativeSuspension.shared`, replacing `GoatBackgroundGraceSubscriber.swift` + `GoatBackgroundQuiesceModule.swift`) into `GoatPlatformCore` in M2-A/M2-B and enforcing `openConnectionCount() == 0` in CI.
3. **UniFFI Megazord ABI / Package Drift & Shared Root Merge Contention**: `crates/goat2-client-ffi/Cargo.toml` enforces a single staticlib/cdylib ("megazord") so iOS/Android never duplicate the Tokio runtime or UniFFI scaffolding. `M1-0` pre-registers shared `lib.rs` / `Cargo.toml` slots before parallel `M1-A..H` work, and `M1-INT` runs `generate-bindings.sh --check` serially.
4. **Divergent UI Logic Between SwiftUI & Compose**: Enforced by M1's rule that SwiftUI/Compose views hold **presentation state only**—every connection state machine, retry timer, outbox queue, markdown/activity projector, and deep-link security rule lives in Rust (`goat2-client-core`) and is tested once in `cargo test`.
5. **Native Math Rendering Dependency (`ReactNativeEnrichedMarkdown`) & Android JNI Package Coupling**: `apps/mobile/modules/goat-thread-feed/ios/FeedMath.swift:3` imports `ReactNativeEnrichedMarkdown` solely for `RaTeXEngine`/`RaTeXRenderer` (decoupled via a `MathRasterizer` protocol in M2-A), while `GhosttyBridge` and `HighlightsNative` keep their existing Android JNI package names + ProGuard rules (`app.config.ts:455-456`) during coexistence.
