# Windows Authenticode signing through SignPath (opt-in prep)

## Goal
GOAT 2's Windows release files (the five first-party binaries, the desktop exe and the NSIS setup exe) can be
Authenticode-signed through SignPath Foundation once onboarding finishes, behind an explicit switch. While the switch is
off, or while signing fails, every Nightly, Stable and dry-run build passes and ships exactly as before.

## Baseline & Audit Evidence
- Baseline: origin/goat2 `3676f7f336` (2026-12-09).
- Reference, read-only (observed via `gh api`): lidge-jun/opencodex `scripts/ci/windows-signing-plan.sh`,
  `scripts/ci/verify-authenticode.ps1`, `scripts/ci/apply-signed-windows-artifact.ps1`,
  `.github/workflows/windows-signing-test.yml`, `structure/ops/windows-code-signing.md`.
- SignPath action tags (observed): v3.0 `f6d04783` (opencodex pin), v3.2 `a2c5b60d9c75f073142b653c354b632eedce097b` (latest, used here).
- Inferred from reading `.github/workflows/goat2-release.yml` at the baseline: the Windows legs of `desktop_other`
  build the binaries into `target/<triple>/release/`, `package-platform-release.ts` fuses `electron.exe` and runs
  `makensis` in one call, the verify step installs the setup exe silently, and `assemble` hashes and signs feeds later,
  so signing before upload keeps checksums and feeds consistent.
- GOAT 1 has no Windows code signing (`goat-nightly.yml:379,722`, unsigned policy); nothing to lift.

## Decisions
- Three signing points per leg, because Authenticode rewrites bytes: binaries before packaging, the fused desktop exe
  before a second `makensis` (new packager seam `--windows-stage-dir`), the setup exe before verify.
- Plan/stage/apply/rebuild/verify in TypeScript (`scripts/release/windows-signing.ts`) so the logic is unit-tested on
  any OS with a fake runner; opencodex uses bash + PowerShell.
- Gate: `vars.GOAT2_SIGNPATH_ENABLED == 'on'` plus `secrets.SIGNPATH_API_TOKEN` and three variables; a test policy
  signs dry runs only. All SignPath steps `continue-on-error`; swaps are all-or-nothing with rollback.
- `verify-release-artifacts.ts platform` checks Authenticode only for scopes the steps reported signed
  (`--expect-authenticode`, `--authenticode-scopes`); a claimed signature that fails verification fails the step.
- Job timeout grows 120 -> 165 min only when the switch is on (3 requests x 15 min).
- To stay within the 1000-line ratchet, the Windows platform fixtures moved from `verify-release-artifacts.test.ts` to
  `verify-platform-test-fixtures.ts`, and the stage-dir test lives in `package-windows-stage.test.ts`.

## Branches & Commits
- Branch `goat2-windows-signpath` from `3676f7f336`.

## Proofs
- Red first (observed): with the three implementation files set aside, `windows-signing.test.ts` failed to load,
  `verify-release-artifacts.test.ts` 8/9, and the stage-dir test 0/1.
- `node --test scripts/release/*.test.ts`: 144 tests, 138 pass, 0 fail, 6 skipped (existing environment skips: no pwsh on
  macOS, no downloaded Nightly scratch).
- `actionlint` 1.7.12 with shellcheck on `goat2-release.yml`: clean. All new `uses:` pinned by full SHA.
- `pnpm check:ratchets`: pass (file-lines-over-1000 9/9). `python3 scripts/v1-lift.py --check`: 0 problems.
- NOT RUN: a real SignPath request (needs onboarding and the secret); the Windows legs on GitHub runners
  (release workflow runs only on tags and dispatch); `Get-AuthenticodeSignature` against a real signed file (macOS host).

## Open
- SignPath Foundation onboarding: code signing policy page and attribution on the download page.
- Confirm with SignPath that the renamed Electron exe may carry the Foundation certificate, and whether binaries
  cross-built on lidge (self-hosted) are an accepted origin.
- Follow-ups: sign `Uninstall.exe` (NSIS `!uninstfinalize`), and state the per-release signing outcome in the release notes
  (opencodex `windows-signing-outcome.sh`).
