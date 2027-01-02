# Stable Promotion Ladder (`Nightly -> RC -> Canary -> Stable`), `GOAT2_STABLE_HOLD`, and T+75m Emergency Rollback

This runbook covers the deterministic **No-Rebuild Promotion Ladder** for GOAT 2 Stable releases, the fail-closed **`GOAT2_STABLE_HOLD`** guard, and the **T+75m Emergency Rollback** procedure.

As of 2027-01-02, every published Stable, from `goat2-v0.1.0` on, has used the rebuild in section 1.1. `goat2-promote.yml` and `goat2-rollback.yml` have not run yet, so start with their dry runs. The `v1.0.0` and `v1.0.1` tags below are examples.

Related references:
- [docs/RELEASE.md](../RELEASE.md) — release channels, signing keys, and ML-DSA-65 requirements.
- [docs/operations/windows-signpath.md](./windows-signpath.md) — Windows Authenticode SignPath signing.
- [scripts/release/promotion-ladder.ts](../../scripts/release/promotion-ladder.ts) and [scripts/release/promotion-verify.ts](../../scripts/release/promotion-verify.ts).
- [scripts/release/rollback-stable.ts](../../scripts/release/rollback-stable.ts).
- [.github/workflows/goat2-promote.yml](../../.github/workflows/goat2-promote.yml) and [.github/workflows/goat2-rollback.yml](../../.github/workflows/goat2-rollback.yml).

---

## 1.1 Fast Stable rebuild from a published Nightly

`goat2-release.yml` supports a Stable rebuild driven by one published Nightly tag. The
`nightly_tag` input resolves to the full commit from the Nightly release manifest after
the checkout-owned Ed25519 key verifies `SHA256SUMS.sig`. The manifest, signed sums,
release key identity, feeds, host metadata, every checksummed asset, `goat2` ancestry,
and exact full-CI result are checked before any build runner starts.

The Stable build keeps channel-bound outputs on the Stable path.

| Input | Stable promotion treatment | Reason |
|---|---|---|
| `goat2-host`, `goat2`, `goat2-acp-mcp-bridge`, `goat2-screen-cell` | Rebuilt | `GOAT2_BUILD_VERSION` is embedded at compile time. |
| Pen | Rebuilt | The release version is embedded and verified by the bundle checks. |
| macOS app, Linux packages, Windows installers | Rebuilt, signed, and verified | Bundle IDs, schemes, feeds, `build-info.json`, notarization, and SignPath (when it is on) depend on Stable identity. |
| Web `dist` | Reused on `desktop_other` and Windows when the signed Nightly publishes `goat2-web-dist-<shortSha>.tar.gz` | The Vite build receives no channel or version input. The existing macOS app builder still runs its integrated web build. |
| CUA driver | Fetched through its pinned external release flow | Its commit, version, digest, and provenance are fixed by `scripts/fetch-cua-driver.sh`. |

The web artifact is optional for compatibility with older Nightly releases. A missing
or unverifiable artifact causes the affected leg to run its ordinary web build. Stable
feeds, host feeds, Ed25519 signatures, ML-DSA-65 signatures, and notarization remain part of
every Stable publish, and so does Windows SignPath while it is on. The commands are in
[RELEASE.md](../RELEASE.md#4-promote-a-published-nightly-to-stable).

This path is separate from the staged no-rebuild ladder below. The ladder promotes a
Stable-family release whose desktop identity and host version were built for Stable.

---

## 1. No-Rebuild Promotion Ladder Architecture

Every desktop build embeds its bundle ID and `GOAT2_BUILD_VERSION=<tag>` at build time:
- **Nightly** (`goat2-v<X.Y.Z>-nightly.<YYYYMMDD>.<N>`) uses bundle ID `si.goat.goat2.nightly`, port `3874`, `~/.goat2`, and `feeds/nightly.json`.
- **Release train (RC -> Canary -> Stable)** uses bundle ID `si.goat.goat2`, port `3875`, `~/.goat2-release`, and `GOAT2_BUILD_VERSION=goat2-v<X.Y.Z>`.

To promote **without rebuilding binaries** while respecting Desktop (`apps/desktop/src/updates/updateIntegrity.ts`) and Rust Host (`crates/goat2-host-service/src/update/release_source.rs`) invariants:

| Stage | GitHub Release State (`goat-si/goat2-releases`) | Feeds Synced on `main` | Binary Build? |
|---|---|---|---|
| **Nightly** | `goat2-v<X.Y.Z>-nightly.<...>`, `prerelease: true`, `make_latest: "false"` | `feeds/nightly.json`, `feeds/host-nightly.json` | Built once on Nightly |
| **RC** | `goat2-v<X.Y.Z>`, `prerelease: true`, `make_latest: "false"` (via `goat2-release.yml` with `channel=stable, stage=rc`) | None. The release's own `latest.json` is signed with `channel: "rc"` | **Single immutable release-family build** from soaked Nightly SHA |
| **Canary** | Same immutable `goat2-v<X.Y.Z>` release (unchanged assets) | `feeds/canary.json` (signed with `channel: "canary"`, monotonic serial) + `feeds/stage-canary.json` | **0 binary rebuilds** |
| **Stable** | Same immutable `goat2-v<X.Y.Z>` flipped to `prerelease: false`, `make_latest: "true"` | `feeds/latest.json` (signed with `channel: "latest"`, monotonic serial), verbatim `feeds/host-latest.json`, `latest`, `install-goat2-server.{sh,ps1}` | **0 binary rebuilds** |

Signing the RC's `latest.json` with `channel: "rc"` and `feeds/canary.json` with `channel: "canary"` prevents a staged feed from ever retargeting Stable desktop clients (`apps/desktop/src/updates/updateIntegrity.ts` requires `channel: "latest"`). Direct `nightly -> stable` no-rebuild promotion is refused fail-closed because Nightly artifacts carry `si.goat.goat2.nightly` and a nightly `GOAT2_BUILD_VERSION`.

---

## 2. Mandatory Fail-Closed Promotion Gates

Both `scripts/release/promotion-ladder.ts` and `.github/workflows/goat2-promote.yml` enforce every gate before any mutation:

1. **Exact commit & ancestry**: 40-char commit SHA matches the source release manifest (`commit`), release title `(<shortSha>)`, and is an ancestor of `origin/goat2` (`ahead_by == 0`).
2. **`ci:full` GREEN on exact SHA**: Completed successful `ci.yml` run for that exact commit covering all 5 `REQUIRED_CI_JOBS` (`Rust`, `Cross-platform`, `Web & Desktop`, `Web browser`, `Repo Hygiene`).
3. **24-hour soak age** (every step, RC -> Canary too): Elapsed time since the source release's `published_at` must be `>= 24h`. The release stays the same from RC on, so moving to Canary does not restart the clock (missing/invalid/future timestamps fail closed). Waivable **only** via explicit `workflow_dispatch` `hotfix_override` (`>= 8` non-whitespace chars naming the incident and reason; never via a git tag trailer).
4. **`GOAT2_STABLE_HOLD` and legacy `GOAT_STABLE_HOLD`**. Any non-empty value on `goat-si/goat` other than `false`, `0`, or `off` (case-insensitive) blocks Stable promotion loudly (`exit 1`). Even `--hotfix-override` cannot bypass it.
5. **Zero open `release-blocker` issues (no bypass)**: `goat-si/goat` open issues labeled `release-blocker` (PRs excluded) must equal `0`. Even `--hotfix-override` cannot bypass them.
6. **Full artifact & cryptographic re-verification (no rebuild)**:
   - Re-hashes every release asset against `SHA256SUMS`: macOS DMG & ZIP, Linux `tar.gz` (plus any `.AppImage` / `.deb` shipped), Windows setup executables (their Authenticode signature is not checked here), all 5 `goat2-host-*` archives, installers, manifest, feeds, and `release-public-key.pem`.
   - Verifies `SHA256SUMS.sig` (Ed25519) and `SHA256SUMS.mldsa65.sig` (ML-DSA-65, required for Stable) against **trusted** keys checked out at `${{ github.workflow_sha }}` (never trusting `release-public-key.pem` from the mutable release).
   - Cross-checks any present `latest*.yml` (`latest.yml`, `latest-mac.yml`, `latest-linux.yml`) SHA-512 base64 digests and sizes.
   - Syncs `feeds/host-latest.json` byte-for-byte verbatim from the signed release so Rust host `verify_signed_sums_once` always passes.
7. **Monotonic updater feed serial**: `nextSerial = max(currentTargetSerial + 1, sourceFeedSerial, epochSeconds(now))`. Non-monotonic serials are refused in both `promotion-ladder.ts` and `publish-release.ts`.

---

## 3. Operator Commands: Promotion & `GOAT2_STABLE_HOLD`

### Engage, inspect, and lift `GOAT2_STABLE_HOLD`

Rollback sets the canonical `GOAT2_STABLE_HOLD`. Check both names before lifting a hold. A legacy hold must be cleared separately after its incident is resolved. Restart any run that captured an active hold.

The publish jobs read the source repository's variables again before minting the release token and before writing. If the workflow token cannot list repository variables, configure the secret `GOAT2_STABLE_HOLD_READ_TOKEN` with Variables read access only on the source repository. An unreadable or incomplete list blocks publication.

```bash
# Engage emergency hold (blocks Stable in goat2-release.ts, goat2-release.yml, and goat2-promote.yml):
gh variable set GOAT2_STABLE_HOLD --repo goat-si/goat --body true

# Inspect both names, including the legacy variable if present
gh api --paginate repos/goat-si/goat/actions/variables --jq '.variables[] | select(.name == "GOAT2_STABLE_HOLD" or .name == "GOAT_STABLE_HOLD") | {name,value}'

# Lift hold ONLY after incident resolution and zero open release-blocker issues:
gh variable set GOAT2_STABLE_HOLD --repo goat-si/goat --body false
```

### Dry-run promotion verification (local or CI, zero mutations)

```bash
# Local read-only dry-run (canary -> stable):
node scripts/release/promotion-ladder.ts \
  --from canary \
  --to stable \
  --source-tag goat2-v1.0.0 \
  --trusted-public-key-file apps/desktop/resources/release-public-key.pem \
  --dry-run

# CI dry-run via workflow_dispatch (runs on GitHub-hosted ubuntu-24.04):
gh workflow run goat2-promote.yml -R goat-si/goat --ref goat2-v1.0.0 \
  -f from_stage=canary -f to_stage=stable -f source_tag=goat2-v1.0.0 -f dry_run=true
```

### Cut the single immutable RC build (once per version)

```bash
# Pushing the tag goat2-v1.0.0 also starts a run that publishes Stable directly once the Nightly is 24 h old.
# Cancel that run before you dispatch the RC.
# Builds goat2-v1.0.0 once as a staged prerelease (prerelease=true, make_latest=false) without touching Stable feeds:
gh workflow run goat2-release.yml -R goat-si/goat --ref goat2-v1.0.0 \
  -f channel=stable -f stage=rc -f version=1.0.0 -f nightly_tag=<nightly-tag> -f publish=true
```

### Execute production promotion in CI (protected tag ref required)

Production execution runs exclusively inside `goat2-release-assemble` (Ed25519 feed signing) and `goat2-release-publish` (GitHub App publish token) so signing keys never leave CI:

```bash
# RC -> Canary (no rebuild, >=24h after the RC was published):
gh workflow run goat2-promote.yml -R goat-si/goat --ref goat2-v1.0.0 \
  -f from_stage=rc -f to_stage=canary -f source_tag=goat2-v1.0.0 -f dry_run=false

# Canary -> Stable (no rebuild; the gate counts from the RC's publication, so wait for the Canary soak yourself):
gh workflow run goat2-promote.yml -R goat-si/goat --ref goat2-v1.0.0 \
  -f from_stage=canary -f to_stage=stable -f source_tag=goat2-v1.0.0 -f dry_run=false

# Emergency P0 Hotfix (RC -> Stable with audited 24h soak waiver; STILL enforces hold + release-blocker):
gh workflow run goat2-promote.yml -R goat-si/goat --ref goat2-v1.0.1 \
  -f from_stage=rc -f to_stage=stable -f source_tag=goat2-v1.0.1 \
  -f hotfix_override="INC-20261213-01: P0 crash fix" -f dry_run=false
```

---

## 4. T+75m Emergency Rollback Runbook

> **Critical Client Behavior (Downgrade & Serial Monotonicity):**
> - **Updater serial monotonicity:** Desktop clients persist `lastSeenSerial` per channel in `desktop-update-feed-serial.sqlite` (`apps/desktop/src/updates/feedSerial.ts`). **Never** revert `feeds/latest.json` by copying an older release's `latest.json` verbatim — its lower `serial` will be rejected by every client that saw the broken release. `rollback-stable.ts` always mints and signs a fresh feed with `rollbackSerial = max(brokenLiveSerial + 1, epochSeconds(now))`.
> - **No silent downgrade (`allowDowngrade=false`):** Both Desktop (`DesktopUpdates.ts`) and Rust Host (`release_source.rs`) refuse silent automatic SemVer downgrades. Rolling back immediately protects all not-yet-upgraded users and fresh installs (`/releases/latest`, `feeds/latest.json`, `feeds/host-latest.json`) without breaking updater feeds. Users already on the broken version either reinstall Prior-Known-Good (PKG) (or run `goat2-host update --version <pkg-tag> --allow-downgrade`) or upgrade to the forward hotfix (`X.Y.(Z+1)`).
> - **ML-DSA-65 continuity:** Once Stable ships `SHA256SUMS.mldsa65.sig`, `rollback-stable.ts` refuses to roll back to an Ed25519-only PKG (which would strand Stable hosts enforcing ML-DSA-65).

### Minute-by-Minute Execution Timeline

| Window | Owner Action | Exact Command / Gate |
|---|---|---|
| **T+0..T+5m** | Freeze all forward Stable promotions immediately. | `gh variable set GOAT2_STABLE_HOLD --repo goat-si/goat --body true` |
| **T+5..T+15m** | Validate rollback plan (dry-run) against verified Prior-Known-Good (PKG) release (or `--mode freeze-only` if no earlier Stable is safe). | `node scripts/release/rollback-stable.ts --mode rollback --incident INC-XXXX --broken-tag goat2-v1.0.1 --target-tag goat2-v1.0.0 --trusted-public-key-file apps/desktop/resources/release-public-key.pem --dry-run` |
| **T+15..T+30m** | Dispatch live rollback workflow on protected tag ref (signing key stays in `goat2-release-assemble`). | `gh workflow run goat2-rollback.yml -R goat-si/goat --ref goat2-v1.0.0 -f mode=rollback -f incident=INC-XXXX -f broken_tag=goat2-v1.0.1 -f target_tag=goat2-v1.0.0 -f confirm_rollback=goat2-v1.0.1-to-goat2-v1.0.0 -f execute=true` |
| **T+30..T+45m** | Workflow atomically demotes broken release (`prerelease=true, make_latest=false` + incident banner), promotes PKG (`make_latest=true`), and syncs signed `feeds/latest.json` (`serial > brokenSerial`), verbatim PKG `feeds/host-latest.json`, `latest`, and `install-goat2-server.{sh,ps1}`. Never delete the broken tag or assets. Job `mirror_public` then updates the release pages on `goat-si/goat`. | Watch `gh run watch <run-id> -R goat-si/goat --exit-status` |
| **T+45..T+60m** | Open `release-blocker` issue on `goat-si/goat` and verify live distribution endpoints. | Verify live `feeds/latest.json` (`version == PKG`, `serial > brokenSerial`, valid `manifestSignature`), `feeds/host-latest.json` (matches PKG `SHA256SUMS`), `latest` pointer, and `GET /repos/goat-si/goat2-releases/releases/latest`. |
| **T+60..T+75m** | Publish status note for already-upgraded users and kick off forward hotfix (`X.Y.(Z+1)`) promoted with `hotfix_override` once fixed and `ci:full` GREEN. | Keep `GOAT2_STABLE_HOLD=true` until hotfix is verified and `release-blocker` is closed. |

### First-Ever Stable (`v1.0.0`) Freeze-Only Procedure

Earlier Stable releases exist, so a rollback normally has a PKG. If none of them is safe, run `--mode freeze-only`, shown here for `v1.0.0`. This sets `GOAT2_STABLE_HOLD=true`, demotes `goat2-v1.0.0` off `/releases/latest`, removes `feeds/host-latest.json` and `main/latest` (so `install-goat2-server.sh` fails closed instead of installing broken `v1.0.0`), and publishes a signed empty-platforms hold `feeds/latest.json` with a bumped monotonic serial (Desktop clients receive an explicit `updateDiagnostic08` hold error instead of downloading broken `v1.0.0` while awaiting the `v1.0.1` hotfix):

```bash
# 1. Engage hold (T+0..T+5m)
gh variable set GOAT2_STABLE_HOLD --repo goat-si/goat --body true

# 2. Dispatch freeze-only rollback (demotes v1.0.0 off /releases/latest and publishes signed empty-platforms hold feed with bumped serial)
gh workflow run goat2-rollback.yml -R goat-si/goat --ref goat2-v1.0.0 \
  -f mode=freeze-only -f incident=INC-XXXX -f broken_tag=goat2-v1.0.0 \
  -f confirm_rollback=goat2-v1.0.0-freeze-only -f execute=true
```

### Post-Rollback Verification Commands

```bash
# 1. Confirm GOAT2_STABLE_HOLD is active
gh variable get GOAT2_STABLE_HOLD --repo goat-si/goat

# 2. Confirm GitHub /releases/latest points to PKG (or is cleared in freeze-only)
gh api repos/goat-si/goat2-releases/releases/latest --jq '{tag_name, prerelease, draft}'

# 3. Inspect synced main feeds and monotonic serial
curl -fsSL https://raw.githubusercontent.com/goat-si/goat2-releases/main/feeds/latest.json \
  | jq '{version, channel, serial, expiresAt, hasSig: (.manifestSignature != null), platforms: (.platforms | keys)}'
curl -fsSL https://raw.githubusercontent.com/goat-si/goat2-releases/main/latest
```
