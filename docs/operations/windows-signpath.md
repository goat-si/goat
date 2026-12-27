# Windows Authenticode signing through SignPath

GOAT 2 can Authenticode-sign its Windows release files through [SignPath Foundation](https://signpath.org), the free
code signing service for open source projects. The integration is **off**: until the repository variable
`GOAT2_SIGNPATH_ENABLED` is `on`, every Nightly, Stable and dry-run build ships the same unsigned Windows files as before,
built inside the release run, and no SignPath step runs.

When it is on, the Windows legs (`win-x64`, `win-arm64`) leave `.github/workflows/goat2-release.yml` and are built and signed
in a run of `.github/workflows/goat2-windows-release.yml` of their own, on GitHub-hosted runners only. A failed signing
request never breaks the build itself: the part ships unsigned. What was signed is always counted and shown as
`signpath_signed_count=N/6`, and a dry run fails below 6/6, so a refused request never looks green. A published release
fails below 6/6 only when `GOAT2_SIGNPATH_REQUIRED` is `on`.

The signing steps follow the opencodex release workflow (lidge-jun/opencodex `scripts/ci/windows-signing-plan.sh`,
`scripts/ci/apply-signed-windows-artifact.ps1`, `structure/ops/windows-code-signing.md`), adapted to GOAT 2's NSIS installer.


## What gets signed

Only executables built from this repository are signed. SignPath Foundation's policy forbids signing third-party files
with the project certificate, so `hc.exe` (herdr-core), `cua-driver*.exe`, ONNX Runtime,
conpty and Electron's own DLLs keep their upstream form.

| File | Where it ships | SignPath artifact configuration |
|---|---|---|
| `goat2-host.exe`, `goat2.exe`, `goat2-acp-mcp-bridge.exe`, `goat2-screen-cell.exe`, `goat2-pen.exe`, `goat2-pen-rust.exe` | server zip `goat2-host-windows-<arch>.zip` and the desktop install (`resources/bin/`) | `windows-binaries` |
| `GOAT 2.exe` / `GOAT 2 (Nightly).exe` (the fused Electron host) | inside the NSIS installer | `windows-desktop-exe` |
| `GOAT-2-<channel>-<version>-<sha12>-win-<arch>-setup.exe` | release asset | `windows-installer` |

The server zip also holds `node/node.exe`, a copy of the signed `goat2-screen-cell.exe` made while packaging. It needs no
entry of its own (`legacyNodeEntries` in `scripts/release/server-archive-layout.ts` says why it is there).

The binary list comes from `firstPartyWindowsBinaries()` in `scripts/release/windows-signing.ts`, which reads
`GOAT2_CLI_BINARIES` and the Pen 2 binary from `scripts/release/release-types.ts`. When a binary is added there,
add it to the `windows-binaries` configuration too; until then SignPath returns it unsigned, the swap refuses the
whole set, and the leg ships all of them unsigned with a warning (an enforced leg, a dry run or a release with
`GOAT2_SIGNPATH_REQUIRED` on, fails). `goat2-pen-rust.exe` (the Rust Pen 2 node, Phase 4a-2) joined the list on
2026-12-19: the owner adds its `<include>` line below to the live configuration before the first run with SignPath on.


## Why the Windows files are built in a run of their own

SignPath's GitHub connector checks, for open source projects, that "all jobs of the GitHub workflow leading up to the
signing request were executed on GitHub-hosted agents", and the policy `runners.require_github_hosted` "ensure[s] that all
jobs of the workflow are executed on Github-hosted runners"
([SignPath: GitHub](https://docs.signpath.io/trusted-build-systems/github)). Release run 48600638482 had all six
requests refused with "At least one job that had an impact on the artifact creation was executed on a non-github-hosted
runner". The release run builds macOS on the Mac Studio and Linux on lidge, and a reusable workflow would run inside that
same run, so the Windows legs are dispatched as a separate run. Every job of `goat2-windows-release.yml` runs on a
GitHub-hosted runner, and `scripts/release/signpath-workflows.test.ts` fails if the file names a self-hosted runner anywhere.

1. `goat2-release.yml` `prepare` sees `GOAT2_SIGNPATH_ENABLED` on and drops the Windows legs from `desktop_other` and
   `host_xbuild` (route `windows-run`).
2. Its hosted job `windows_signpath` uploads a request record (`windows-signing-request-<run id>-<attempt>`: commit, tag,
   version, channel, dry run, request id) and dispatches `goat2-windows-release.yml` on the release commit itself: the tag
   for a tag push or for a workflow_dispatch run on the release tag (`--ref goat2-v<version>`, refused unless that run
   started on the release commit), or `goat2` for a workflow_dispatch run on `goat2`, and then only while `goat2` is at that
   commit. The Windows run refuses to build if it started on any other commit (the ref moved in between), so SignPath's
   origin data names the commit it builds.
3. The Windows run's `prepare` refuses to build unless its inputs are well formed, its own commit is the release commit,
   its ref is the tag or `goat2`, the commit is on `goat2`, the requesting run is an in-progress `goat2-release.yml` run of
   that commit and attempt whose `windows_signpath` job still runs, and the request record it uploaded names exactly
   this build. A hand-made dispatch with another tag or dry-run value has no matching record.
4. `host_xbuild` cross-builds the Windows host binaries on `ubuntu-24.04` (set `GOAT2_WINDOWS_HOSTED_XBUILD` to `off` to build
   them natively on the Windows runners instead), and `desktop_windows` packages, signs, verifies and smoke-tests each leg
   on `windows-2025` / `windows-11-arm`, with the same step text as `desktop_other` for every shared step. Two parallel
   jobs build each target. `Cross-build host <key> (host)` builds `goat2-host.exe` and `Cross-build host <key> (aux)` builds
   `goat2.exe`, `goat2-acp-mcp-bridge.exe` and `goat2-screen-cell.exe` with the same dependency features. Each job checks its
   own binaries for build-runner paths and the static CRT, and the host job also checks the `goat2-host.exe` manifest. The
   leg waits for both jobs, unpacks both artifacts and checks that all four binaries are there before it signs them.
   While the legs build natively, job `pen_windows` builds `goat2-pen-rust.exe` beside them
   ([The Rust Pen job](#the-rust-pen-job)).
5. Each leg writes `<key>-handoff.json` with the SHA-256 and size of every file it hands over, bound to the commit, tag,
   version, channel, dry run, request and Windows run.
6. `windows_signpath` waits (up to 300 minutes), checks that the run that finished is the one it dispatched, downloads
   each leg's files, verifies them against the handoff manifest (exact file set, SHA-256 and size), counts
   `signpath_signed_count=N/6` into its summary and output, and hands the files to `assemble` under the usual
   `win-<arch>-assets` and `win-<arch>-reports` names. If the Windows run failed, it still counts what was handed over
   (a missing leg counts 0/3) and then fails.

With signing off, nothing of this runs: the Windows legs are built in the release run as before, unsigned.

## Cross-build time, LTO and caches

A cold cross-build of all four binaries in one four-core job took 101 minutes for `win-arm64` (run 50357651304), and
`desktop_windows` waited for it. Three things keep the Windows run shorter.

- The host and aux jobs build in parallel (step 4 above).
- Nightly Rust builds set `CARGO_PROFILE_RELEASE_LTO=false` (Cargo's per-crate thin-local LTO), in the cross-builds and in
  a desktop leg that builds natively. Stable leaves it unset,
  so `lto = "thin"` from `Cargo.toml` applies in full.
- Nightly cross-builds restore the dependency cache (`Swatinem/rust-cache`, shared key
  `goat2-release-xbuild-v2-<key>-nightly`) and the MSVC CRT and Windows SDK download (`goat2-release-xwin-v0.24.2-<target>`,
  only `XWIN_CACHE_DIR/xwin`, so cargo-xwin's `clang-cl` symlink is made fresh on each runner).
  The `ci.yml` job `warm-windows-xbuild-cache` saves both on `goat2` when `ci.yml` is dispatched there with
  `lane=warm-hosted-cache`. A run on a tag can only read caches saved on the default branch, and a release
  run never saves one. Dispatch that lane after the Rust manifests, the lockfile or the toolchain change. The warm job runs the
  release job's own steps up to the cache with the same environment, so the cache key matches
  (`scripts/release/signpath-workflows.test.ts` checks this). The repository's Actions cache holds 10 GB and evicts the least
  recently used entries first. A nightly that finds no cache builds cold and still succeeds.

A leg that builds natively on nightly restores a cache of its own (shared key `goat2-release-v2-<key>`), which the `ci.yml`
job `warm-windows-native-cache` saves on `goat2`. `windows-release-cache-refresh.yml` checks it every three hours while
releases build natively. It dispatches `ci.yml` with `lane=warm-windows-native-cache` when an entry is missing, when
`rust-toolchain.toml` changed, or when `Cargo.lock` changed and the last warm run is at least 3 days old. It waits 6 hours
after a successful warm run and 24 hours after any other. The cross-build cache above still needs a dispatch by hand.
`pr-cache-cleanup.yml` deletes a pull request's own caches when it closes, which leaves more of the 10 GB to these.

Stable restores none of these caches. The stable build that SignPath signs starts from an empty target directory and a fresh
CRT and SDK download, so none of its output comes from an earlier run.

Each cross-build job uploads its cargo `--timings` report as `<key>-<part>-cargo-timings` (kept 7 days).

## The Rust Pen job

With `GOAT2_WINDOWS_HOSTED_XBUILD` `off`, `goat2-pen-rust.exe` is built by `Build Rust Pen <key>` (job `pen_windows`) on the
leg's own kind of runner, while the leg builds the host. Built in the leg it came after the host and added 22 to 37 minutes
to the longest job of a release ([measurements](../design/devlog/2026-12-27-ci-speed-research.md)).

- **Same build.** Commit, toolchain, path remapping, static CRT, LTO choice and `scripts/release/build-pen-rust.sh` arguments
  are those of the leg's serial step. It uses no cache on any channel, so stable starts cold.
- **Signing.** SignPath needs every job of the run on a GitHub-hosted runner, and this one is. No policy names a job
  that must build a file: the cross-build hands binaries over in the same way. The leg still uploads the set, sends the
  request and verifies the signatures.
- **Handover.** The artifact `<key>-pen-rust-bin` holds the exe, `SHA256SUMS` and `BUILD-INFO` (commit, tag, version, target, run
  id). Before anything is signed, the leg fails unless it finds exactly these files, each value is its own, the SHA-256
  matches and the exe prints `pen <version>`.
- **Reruns.** The run id is the same in every attempt. A rerun of the leg alone takes the binary of the earlier attempt,
  which GitHub keeps for one day. That only helps while the release run still waits: once the Windows run has failed, the
  release run stops too, and "Re-run failed jobs" there starts a new Windows run that builds both again.
- **Way back.** Set the repository variable `GOAT2_WINDOWS_PARALLEL_PEN` to `off`, then use "Re-run failed jobs" on the release
  run. It dispatches a new Windows run for the same tag, and each leg builds Pen after the host as before. Delete the
  variable to build in parallel again.

`scripts/release/windows-pen-parallel.test.ts` checks the job, the handover and the way back in Repo Hygiene.

## How a Windows leg signs

Authenticode rewrites the bytes of each file, so each file is signed at the one point where nothing later changes it:

1. **Plan** (`windows-signing.ts plan`) decides once per leg and writes `mode`, `policy` and `trust` outputs.
2. **Is anyone still waiting?** Before each of the three requests the leg checks that the release run's
   `windows_signpath` job is still running. If it was cancelled, timed out or failed, the leg stops instead of asking
   SignPath (and an approver) to sign files nobody will collect.
3. **First-party binaries**, after the Rust and Pen builds (or the hosted cross-build download) and before packaging:
   `stage` copies them out, the artifact goes to SignPath, and `apply` swaps the signed copies into
   `target/<triple>/release/`. The packager then puts the signed copies into both the server zip and the desktop bundle.
4. **Desktop exe**: the packager runs with `--windows-stage-dir $RUNNER_TEMP/ws`, so the fused app folder and
   `installer.nsi` survive packaging. The fused exe goes to SignPath (Electron fuses and the `app.asar` integrity resource
   are written first, so the signature covers them), `apply` swaps it into `ws/app/`, and `rebuild-installer` runs
   `makensis` again. A failed rebuild restores the earlier installer.
5. **Installer**: the setup exe goes to SignPath and `apply` swaps it into `release-platform/`.
6. **Verify** installs the final setup exe silently, smoke-tests the installed binaries, and, for every part the steps
   above reported signed, checks its Authenticode signature
   (`verify-release-artifacts.ts platform --expect-authenticode <trust> --authenticode-scopes <list>`).
7. **Count** (`windows-signing.ts result`) writes `signpath_signed_count=N/3` for the leg: the binaries set, the desktop exe
   (only when the installer was rebuilt around it, otherwise the shipped installer holds the unsigned exe) and the
   installer. The leg writes its handoff manifest and uploads its files, then fails if signing is enforced and N < 3.

`apply` is all or nothing for its set. It swaps nothing unless the SignPath step succeeded, every file came back
under its own name at the artifact root, every returned file differs from the unsigned one, every signature passes for
the plan's trust, and one certificate signed all of them. If a copy fails during the swap, it restores the files it
already replaced. It writes `signed=true` only after the swap, and `signed=false` with a step summary line otherwise.

Signing happens before `assemble`, so `SHA256SUMS`, its signatures and the desktop update feed are computed
over the signed bytes, and the in-app updater installs the same setup exe the release page offers.

## Turning it on

The plan reads one secret and four repository variables (Settings > Secrets and variables > Actions); two more
variables tune the run:

| Name | Kind | Value |
|---|---|---|
| `GOAT2_SIGNPATH_ENABLED` | variable | `on` to build Windows in the GitHub-hosted run and sign; anything else (or unset) keeps signing off |
| `SIGNPATH_API_TOKEN` | secret | API token of the SignPath CI user (submitter role on the project) |
| `SIGNPATH_ORGANIZATION_ID` | variable | SignPath organization ID (a GUID) |
| `SIGNPATH_PROJECT_SLUG` | variable | `goat2` |
| `SIGNPATH_SIGNING_POLICY_SLUG` | variable | `test-signing` during onboarding, `release-signing` once the certificate is issued |
| `GOAT2_SIGNPATH_REQUIRED` | variable | `on` to fail a published release that is not fully signed (6/6); unset ships unsigned parts with a warning |
| `GOAT2_WINDOWS_HOSTED_XBUILD` | variable | `off` to build the Windows host binaries natively on the Windows runners instead of cross-building them on `ubuntu-24.04` |
| `GOAT2_WINDOWS_PARALLEL_PEN` | variable | `off` to build `goat2-pen-rust.exe` in each native Windows leg, after the host; unset builds it in a job of its own |

What a run does:

| Configuration | Dry run (`goat2-dryrun-v*` tag, or dispatch without publish) | Published release |
|---|---|---|
| `GOAT2_SIGNPATH_ENABLED` not `on` | unsigned, built in the release run, no SignPath step | unsigned, built in the release run, no SignPath step |
| on, but the token or a variable is missing or malformed | Windows run, unsigned, **fails** (0/6) | Windows run, unsigned, warning (fails with `GOAT2_SIGNPATH_REQUIRED` on) |
| `test-signing` (any policy other than `release-signing`) | test-signed and verified for test trust; fails below 6/6 | unsigned with a notice: a test certificate never ships (fails with `GOAT2_SIGNPATH_REQUIRED` on) |
| `release-signing` | signed and verified as trusted; fails below 6/6 | signed and verified as trusted; below 6/6 a warning, or a failure with `GOAT2_SIGNPATH_REQUIRED` on |

Malformed means an organization ID that is not a GUID or a slug outside `[a-z0-9-]`; those values reach a step
output and the SignPath API, so the plan refuses them instead of passing them through. Dry runs never reach the
`publish` job, so test-signed files exist only as short-lived workflow artifacts.

A release dispatched on `goat2` (Actions > GOAT 2 Release > Run workflow) with signing on works only for the commit at the
tip of `goat2`: the Windows run must start on the release commit itself. For an older commit, push a
`goat2-dryrun-v<version>` (or `goat2-v<version>`) tag at it; `windows_signpath` says so when it refuses. A release
dispatched on its own tag works wherever `goat2` is, but only on exactly that tag: `goat2-v<version>` with `publish=true`,
`goat2-dryrun-v<version>` without. Such a run uses the workflows and scripts of the tag's commit, so a commit older than
this rule still refuses.

Timeouts: the Windows run's legs get 180 minutes (three SignPath requests capped at 15 minutes each, 840 s of waiting,
the second `makensis`, about 9 minutes for Stable's solid lzma, and up to 90 minutes of waiting for the hosted
cross-build); `windows_signpath` waits up to 300 minutes inside its 330.

## SignPath project setup


1. **Apply to SignPath Foundation** for the open source program with the public repository (`goat-si/goat`, branch
   `goat2`). Foundation requires a code signing policy page and the attribution "Free code signing provided by
   SignPath.io, certificate by SignPath Foundation" on the download page, naming the committers, reviewers and approvers.
   That page is [`docs/security/code-signing.md`](../security/code-signing.md), linked from the root `README.md`.
2. **Create the project** `goat2` with the GitHub repository as its source, and link the trusted build system
   **GitHub.com** (SignPath's GitHub Actions connector). Foundation signs only artifacts the connector can trace to a
   GitHub-hosted run of this repository; both Windows legs run on GitHub-hosted runners (`windows-2025`,
2. **Create the project** `goat2` with the GitHub repository as its source, and link the trusted build system
   **GitHub.com** (SignPath's GitHub Actions connector). Foundation signs only artifacts the connector can trace to a run
   of this repository whose every job ran on a GitHub-hosted runner: the requests come from
   `.github/workflows/goat2-windows-release.yml` runs, never from `goat2-release.yml`.

3. **Create the three artifact configurations** below. Every GitHub artifact reaches SignPath as a zip, so each one
   starts with `<zip-file>` and names the files at the zip root.
4. **Create the signing policies** `test-signing` (test certificate, no approval) and `release-signing` (the
   Foundation certificate, manual approval by an approver).
5. **Create a CI user** with the submitter role, put its API token in `SIGNPATH_API_TOKEN`, and set the variables.

`windows-binaries`:

```xml
<?xml version="1.0" encoding="utf-8"?>
<artifact-configuration xmlns="http://signpath.io/artifact-configuration/v1">
  <zip-file>
    <pe-file-set>
      <include path="goat2-host.exe" />
      <include path="goat2.exe" />
      <include path="goat2-acp-mcp-bridge.exe" />
      <include path="goat2-screen-cell.exe" />
      <include path="goat2-pen.exe" />
      <include path="goat2-pen-rust.exe" />
      <for-each>
        <authenticode-sign />
      </for-each>
    </pe-file-set>
  </zip-file>
</artifact-configuration>
```

`windows-desktop-exe` (one file, `GOAT 2.exe` or `GOAT 2 (Nightly).exe`):

```xml
<?xml version="1.0" encoding="utf-8"?>
<artifact-configuration xmlns="http://signpath.io/artifact-configuration/v1">
  <zip-file>
    <pe-file path="GOAT 2*.exe">
      <authenticode-sign />
    </pe-file>
  </zip-file>
</artifact-configuration>
```

`windows-installer` (one file):

```xml
<?xml version="1.0" encoding="utf-8"?>
<artifact-configuration xmlns="http://signpath.io/artifact-configuration/v1">
  <zip-file>
    <pe-file path="GOAT-2-*-setup.exe">
      <authenticode-sign />
    </pe-file>
  </zip-file>
</artifact-configuration>
```

A wildcard path matches exactly one file unless `max-matches` says otherwise
([SignPath artifact configuration syntax](https://docs.signpath.io/artifact-configuration/syntax)).

The desktop exe is Electron's prebuilt `electron.exe`, renamed, fused and carrying GOAT's `app.asar` integrity
resource. Confirm with SignPath during onboarding that the Foundation certificate may sign it. If it may not, leave
the `windows-desktop-exe` configuration out: that request then fails at once without an approval, the installer keeps
the unsigned app exe, and the binaries and the installer are still signed.


## Testing without publishing

With `SIGNPATH_SIGNING_POLICY_SLUG=test-signing` and signing on, push a `goat2-dryrun-v<version>` tag (or dispatch
**GOAT 2 Release** on `goat2` with publish off, for `goat2`'s tip). The release run's `windows_signpath` job links the
**GOAT 2 Windows release** run it dispatched in its summary. Both Windows legs there send their three requests with
the test certificate, verify the signatures with test trust (the self-signed test root is untrusted on the runner, so
a hash-valid signature with status `UnknownError` or `NotTrusted` passes, `HashMismatch` never does), install and smoke-test the
signed installer, and keep the result as the `win-<arch>-assets` workflow artifact for three days. Each leg's summary
lists `signpath_signed_count=N/3` and the reason for anything that shipped unsigned; `windows_signpath`'s summary shows
`signpath_signed_count=N/6`. A green dry run means 6/6; anything less fails it. That run is the evidence SignPath asks
for before it issues the Foundation certificate.

## Switching to the production certificate

Once SignPath issues it, set `SIGNPATH_SIGNING_POLICY_SLUG` to `release-signing`; no workflow change is needed. Every
release, dry runs included, then sends six signing requests (three per Windows leg), and an approver must approve each
in [app.signpath.io](https://app.signpath.io) within 15 minutes of its submission. The first-party binaries of both legs
are submitted first, the desktop exe and the installer follow packaging. An unapproved request times out and that part
ships unsigned, which fails a dry run. Once releases sign reliably, set `GOAT2_SIGNPATH_REQUIRED` to `on` so a published
release cannot ship a Windows part unsigned. To stop signing at any time, set `GOAT2_SIGNPATH_ENABLED` to anything other
than `on`.


## Verifying

The release verifier checks only what a step reported signed, so an unsigned build verifies exactly as before. A
signed part that fails its check fails the verify step: a signature that verified a moment earlier and no longer does
means the swap went wrong, and the release must not ship it. Release trust requires status `Valid`, a signer subject
of `CN=SignPath Foundation`, an RFC 3161 timestamp, and one signer across all files of a set.

To check a downloaded file by hand, in PowerShell:

```powershell
Get-AuthenticodeSignature .\GOAT-2-nightly-<version>-<sha12>-win-x64-setup.exe | Format-List Status, SignerCertificate, TimeStamperCertificate
```

or from a checkout: `node scripts/release/windows-signing.ts verify --trust release --file <path>` (exit 1 on a problem).

## Limits

- `Uninstall.exe` is written by the installer at install time and stays unsigned. Signing it needs NSIS's
  `!uninstfinalize` hook to submit the uninstaller during `makensis`, which a GitHub-hosted SignPath request
  cannot serve; it is a follow-up.
- If SignPath Foundation will not sign the desktop exe, every leg counts at most 2/3, so dry runs report 4/6 and fail.
  The signed files are still kept as evidence; a switch that drops the desktop exe request from the expected set is a
  follow-up.
- SignPath evaluates its policies for at most three re-runs of a run; re-run a failed Windows leg sparingly, or start a
  new release run.
- The re-check before each request narrows, but cannot close, the window in which the release run is cancelled while a
  request is already waiting for approval. Cancelling `windows_signpath` also cancels the Windows run, except when the
  runner of that job is lost; a lost runner leaves the Windows run to stop at its next re-check.
- When the Windows run failed and only some of its files could be downloaded (a handoff manifest without its files),
  `windows_signpath` fails at the verification without writing `signpath_signed_count`; the Windows run's own leg summaries
  still show each leg's count.
- Someone with write access can dispatch `goat2-windows-release.yml` by hand with exactly the inputs of a waiting release
  run; that only repeats the same build and its requests, never another tag or commit.
- A tag whose commit predates `goat2-windows-release.yml` cannot be signed: the dispatch finds no workflow at that commit.
- Releases published before signing is switched on stay unsigned; the workflow never rewrites a published release.
- A double fault is not covered: if a swap or an installer rebuild fails and restoring the original copy then fails as
  well (a full disk, say), the leg reports the part unsigned, but the file in place may be damaged, and the verify step
  then fails the leg.
- The release page does not state yet whether a release's Windows files were signed. opencodex records a per-file
  outcome bound to the file's SHA-256 and prints it in the release notes (`scripts/ci/windows-signing-outcome.sh`);
  lifting that is a follow-up once signing is live.
- A signed file can still meet SmartScreen reputation warnings until the certificate builds reputation.

## Code

- `.github/workflows/goat2-windows-release.yml`: the GitHub-hosted-only Windows run (request checks, hosted cross-build,
  `pen_windows`, `desktop_windows` with the signing steps), pinned to
  `signpath/github-action-submit-signing-request@a2c5b60d9c75f073142b653c354b632eedce097b` (v3.2).
- `.github/workflows/goat2-release.yml`: `prepare`'s leg choice and job `windows_signpath` (dispatch, wait, check, verify,
  count, hand-over to `assemble`).
- `scripts/release/windows-handoff.ts`: `dispatch-ref`, `check-request`, `request`, `check-parent`, `find-child`,
  `check-child`, `write`, `verify`, `count`; tests in `scripts/release/windows-handoff.test.ts`.
- `scripts/release/windows-signing.ts`: `plan`, `stage`, `apply`, `rebuild-installer`, `verify`, `result`; tests in
  `scripts/release/windows-signing.test.ts`.
- `scripts/release/package-platform-release.ts`: `--windows-stage-dir` (test in `package-windows-stage.test.ts`).
- `scripts/release/verify-release-artifacts.ts`: `--expect-authenticode`, `--authenticode-scopes` (test in
  `verify-release-artifacts.test.ts`).
- `scripts/release/signpath-workflows.test.ts`: the workflow structure (hosted-only Windows run, leg routing, shared-step parity,
  request binding, hand-over, `actionlint`).

