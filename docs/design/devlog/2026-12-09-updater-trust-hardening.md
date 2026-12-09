# 2026-12-09 updater trust hardening (#4762)

Issue: goat-si/goat#4762. Base: origin/goat2 `e3ba18d2d3`. Class C4 (updater signing, verification, release policy).
Scope guard: no edits to `service/fleet_updater/**`, `runtime_install*` (#4746-#4751), Windows service/Defender (#4763),
Windows NSIS/helper (#4764) or systemd/launchd templates (#4765).

## Plan

### 1. Rollback and channel policy on every server update (P0)
Every automatic and fleet caller runs `goat2-host update --version <v>` (auto_update.rs `server_update_argv`,
fleet_updater `stage_own_server`, the Update dialog), so the policy lives in that one path and fleet code stays untouched.
- `release_source::check_update_target(resolved, current, allow)`: on a release build (`channel_of(current)` is Some)
  refuse a resolved version that is not a release tag (fail closed), a different channel unless `--allow-channel-switch`,
  and an older release unless `--allow-downgrade`. Local/dev builds (no channel) keep today's behavior.
- `release.rs` `stage_and_publish_trusting`: run it for every download (explicit `--version` included) and again on the
  staged binary's own version (covers `--archive`), before publishing.
- `parse_host_feed`: require the feed's `channel` field and refuse one that disagrees with the tag's channel.
- `update.rs` `Options::parse`: `--allow-downgrade`, `--allow-channel-switch`.
- `refuse_rollback` stays for fleet_updater/entries.rs (offer filtering).

### 2. Ed25519 trust anchor compiled into release builds, with a key ring (P1)
- `signature.rs`: `EMBEDDED_RELEASE_ED25519_PUBLIC_KEYS` (include_str of `apps/desktop/resources/release-public-key.pem`,
  a list so a second key can be added for rotation). Release builds (`channel_of(build)` Some) refuse `--public-key`,
  `GOAT2_RELEASE_PUBLIC_KEY[_PATH]` and ignore the sibling file; local builds keep the current lookup.
- Verification accepts a signature from any key in the ring (SHA256SUMS and the direct archive signature).
- ML-DSA-65 embedded key stays None: it needs the owner's key (pq.rs already embeds once committed). NOT in this slice.

### 3. Windows keyring ACL, reparse points, staging DACL (P1)
- `service/updater.rs`: `open_regular_readonly_nofollow` opens with FILE_FLAG_OPEN_REPARSE_POINT on Windows and refuses a
  reparse point; `load_keyring_from_file` refuses a keyring another principal can write (owner_acl `foreign_writer`).
- `update/stage.rs` + `update/release.rs`: stage roots go through `goat2_host_kit::staging::make_staging_private` on Windows.

### 4. Desktop manifest signature, expiry, channel (P1)
- Release (`scripts/release/verify-release-artifacts.ts`): the desktop feed gains `channel`, `expiresAt`
  (builtAt + TTL: nightly 30 d, stable 120 d) and `manifestSignature`/`manifestSignatureAlgorithm: "ed25519"` over the same
  canonical payload as `createCanonicalManifestPayload`; production (`requireFeedSignature`) refuses to emit an unsigned feed.
- Client: packaged builds pass `requireSignedManifest: true`; with it, a missing `expiresAt` or missing `channel` is refused.
- Host feed `host-<feed>.json` is not signed separately: it is listed in the signed SHA256SUMS, and the host checks the
  staged, signature-verified binary's own version against the feed tag plus the policy in 1.

### 5. macOS .app verification (P1)
- `applyVerifiedUpdate.ts` `verifyMacApp`: staged `CFBundleShortVersionString` must equal the offered version (backend passes
  `expectedVersion`); packaged builds refuse when the running app has no TeamIdentifier and when the staged team differs;
  the staged app must satisfy the running app's Designated Requirement (`codesign -d -r-` then
  `codesign --verify --deep --strict -R=<requirement>`).

### 6. install-goat2-server.ps1 (P0)
- Pinned Ed25519 release key (raw 32 bytes of release-public-key.pem; a node test keeps them equal) and a pure PowerShell
  RFC 8032 verifier (System.Numerics.BigInteger + SHA-512). Any hash taken from a SHA256SUMS needs a valid
  `SHA256SUMS.sig` first; an explicit `-Sha256` (the SSH prepare path passes the controller-verified hash) stays the trust root.
- Downloads go through one function that follows redirects by hand (max 3) and checks every hop like Rust
  `target_allowed`: https on a non-local host, http only from and to loopback; `-BaseUrl` itself must pass.

## Verification plan
- Rust: red-first unit tests in release_source_tests.rs / tests.rs (downgrade, cross-channel, unparseable, flags, feed channel,
  embedded ring, overrides refused on release builds, rotation), `cargo test -p goat2-host-service update::`, fmt, clippy.
- Desktop: vitest red-first in updateIntegrity/ElectronUpdaterAdapter/applyVerifiedUpdate/desktopUpdateBackend tests.
- Release scripts: node --test verify-release-artifacts.test.ts (signed manifest verifies with the desktop verifier).
- PowerShell: node --test harness driving pwsh (portable pwsh in the lane scratch folder locally; ubuntu runners ship pwsh):
  RFC 8032 vectors, tampered SHA256SUMS + zip refused before any exec, http BaseUrl refused, bad redirect refused.
- Windows-only Rust tests compile behind cfg(windows): NOT RUN locally.

## Plan audit (round 1, gpt-6.1-terra xhigh) and how each P1 was folded in
1. Host feed not authenticated: fixed. The feed is saved under its published name and its exact bytes must match the
   `host-<feed>.json` entry of the signed SHA256SUMS (every release lists it; publish-release.ts syncs the same bytes to
   `feeds/`). The `channel` field must equal the tag's channel. A replayed older feed plus its older signed SUMS is
   refused by the rollback policy. Server-side expiry (freeze attacks) needs feed re-signing infrastructure: follow-up.
2. Stable ML-DSA-65 key missing: owner prerequisite, unchanged and reported. A stable build refuses every update until the
   owner commits `release-mldsa65-public-key.pem` (pq.rs); this slice does not weaken that.
3. Desktop rollout order: the release that ships the strict client is built by the same workflow that now signs its feed,
   so a strict client never meets an unsigned feed from its own channel. Older clients already verify any
   `manifestSignature` with the same canonical payload and key; verify-release-artifacts.test.ts checks the written feed
   with the client's own `createCanonicalManifestPayload` + `verifyDetachedSignatureBytes`.
4. TTL: one 365-day lifetime (`DESKTOP_FEED_LIFETIME_DAYS`), clients refuse an expiry more than 400 days ahead. A channel
   with no release for a year stops offering updates until the next release re-signs its feed. Feed renewal without a
   release: follow-up.
5. Windows proof: PowerShell logic runs under pwsh 7.4 here (scripts/release/install-script-trust.test.ts); Windows
   PowerShell 5.1 and the cfg(windows) Rust tests run on a Windows mesh host after the push.
6. Channel switch: automatic and fleet paths stay on their own channel's feed, so they never cross; an operator switches
   with `goat2-host update --allow-channel-switch --version <tag>` (and `--allow-downgrade` for an older release).

## Status
- Rust policy, feed binding, Ed25519 ring: red-first (3 tests failed with the checks disabled), `cargo test -p
  goat2-host-service --lib update::` 96 passed.
- Desktop signed feed: red-first in updaterSecurity.test.ts and desktopUpdateBackend.signedFeed.test.ts; apps/desktop
  `src/updates/*.test.ts` 204 passed.
- macOS: red-first in applyVerifiedUpdate.test.ts (version, missing team, ad-hoc staged app, designated requirement).
- install-goat2-server.ps1: 5 tests, all failed against the old script, all pass now.
- Windows: see below.

## C-Gate review (gpt-6.1-terra xhigh)
- Round 1 at `7ab76a5c87`: one P1. The new downloader sent no User-Agent, and api.github.com refuses such requests,
  so explicit `-Version` installs would fail. Fixed in `0a5619b1fb`; the test mirror now refuses requests without one.
- Round 2 at `96f131c309`: P1 closed, no new P0/P1.

## Windows evidence (DESKTOP-7ITA50E, Windows PowerShell 5.1.26100, MSVC Rust)
- `7ab76a5c87`: Ed25519 RFC 8032 vectors and the redirect-policy table pass under 5.1. The keyring test fixture was wrong
  (SPKI instead of raw key), and the download-folder test never ran because update/tests is unix-only. Both fixed in
  `96f131c309`.
- `96f131c309`: under 5.1 the real published nightly SHA256SUMS verifies with the pinned key in 1.37 s through
  GitHub's redirects, a tampered copy is refused, and the API lookup works. A full
  `install-goat2-server.ps1 -Version goat2-v0.1.0-nightly.20261209.2 -NoService` installed into a scratch prefix (exit 0).
  `cargo test`: service::updater::windows_tests 2/0, update::windows_tests 1/0, update:: 53/0, no warnings.
- NOT RUN: a packaged, notarized macOS update against real codesign (covered by fakes plus a manual
  `codesign -R=<designated requirement>` check on an installed GOAT 2 (Nightly)).
