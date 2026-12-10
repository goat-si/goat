# Windows Authenticode signing through SignPath

GOAT 2 can Authenticode-sign its Windows release files through [SignPath Foundation](https://signpath.org), the free
code signing service for open source projects. The release workflow carries the integration, and it is **off**: until
the repository variable `GOAT2_SIGNPATH_ENABLED` is `on` and the SignPath secret and variables are set,
every Nightly, Stable and dry-run build ships the same unsigned Windows files as before, and no SignPath step runs.
When it is on, signing still never fails a release: every SignPath step continues on error, and a signed file replaces
the unsigned one only after its signature verified. On any failure the leg logs a warning and ships the unsigned file.

The design follows lidge-jun/opencodex (`scripts/ci/windows-signing-plan.sh`, `scripts/ci/apply-signed-windows-artifact.ps1`,
`structure/ops/windows-code-signing.md`), adapted to GOAT 2's NSIS installer and its two Windows legs (`win-x64`,
`win-arm64` in `desktop_other` of `.github/workflows/goat2-release.yml`).

## What gets signed

Only executables built from this repository are signed. SignPath Foundation's policy forbids signing third-party files
with the project certificate, so `hc.exe` (herdr-core), the bundled Node, `cua-driver*.exe`, ONNX Runtime,
conpty and Electron's own DLLs keep their upstream form.

| File | Where it ships | SignPath artifact configuration |
|---|---|---|
| `goat2-host.exe`, `goat2.exe`, `goat2-acp-mcp-bridge.exe`, `goat2-screen-cell.exe`, `goat2-pen.exe` | server zip `goat2-host-windows-<arch>.zip` and the desktop install (`resources/bin/`) | `windows-binaries` |
| `GOAT 2.exe` / `GOAT 2 (Nightly).exe` (the fused Electron host) | inside the NSIS installer | `windows-desktop-exe` |
| `GOAT-2-<channel>-<version>-<sha12>-win-<arch>-setup.exe` | release asset | `windows-installer` |

The binary list comes from `firstPartyWindowsBinaries()` in `scripts/release/windows-signing.ts`, which reads
`GOAT2_CLI_BINARIES` and the Pen 2 binary from `scripts/release/release-types.ts`. When a binary is added there,
add it to the `windows-binaries` configuration too; until then SignPath returns it unsigned, the swap refuses the
whole set, and the leg ships all five unsigned with a warning.

## How a Windows leg signs

Authenticode rewrites the bytes of each file, so each file is signed at the one point where nothing later changes it:

1. **Plan** (`windows-signing.ts plan`) decides once per leg and writes `mode`, `policy` and `trust` outputs.
2. **First-party binaries**, after the Rust and Pen builds (or the lidge cross-build download) and before packaging:
   `stage` copies them out, the artifact goes to SignPath, and `apply` swaps the signed copies into
   `target/<triple>/release/`. The packager then puts the signed copies into both the server zip and the desktop bundle.
3. **Desktop exe**: when the plan signs, the packager runs with `--windows-stage-dir $RUNNER_TEMP/ws`, so the fused
   app folder and `installer.nsi` survive packaging. The fused exe goes to SignPath (Electron fuses and the
   `app.asar` integrity resource are written first, so the signature covers them), `apply` swaps it into
   `ws/app/`, and `rebuild-installer` runs `makensis` again. A failed rebuild restores the earlier installer.
4. **Installer**: the setup exe goes to SignPath and `apply` swaps it into `release-platform/`.
5. **Verify** (the existing step) installs the final setup exe silently, smoke-tests the installed binaries, and, for
   every part the steps above reported signed, checks its Authenticode signature
   (`verify-release-artifacts.ts platform --expect-authenticode <trust> --authenticode-scopes <list>`).

`apply` is all or nothing for its set. It swaps nothing unless the SignPath step succeeded, every file came back
under its own name at the artifact root, every returned file differs from the unsigned one, every signature passes for
the plan's trust, and one certificate signed all of them. If a copy fails during the swap, it restores the files it
already replaced. It writes `signed=true` only after the swap, and `signed=false` with a step summary line otherwise.

Signing happens before `assemble`, so `SHA256SUMS`, its signatures and the desktop update feed are computed
over the signed bytes, and the in-app updater installs the same setup exe the release page offers.

## Turning it on

The plan reads one secret and four repository variables (Settings > Secrets and variables > Actions):

| Name | Kind | Value |
|---|---|---|
| `GOAT2_SIGNPATH_ENABLED` | variable | `on` to sign; anything else (or unset) keeps signing off |
| `SIGNPATH_API_TOKEN` | secret | API token of the SignPath CI user (submitter role on the project) |
| `SIGNPATH_ORGANIZATION_ID` | variable | SignPath organization ID (a GUID) |
| `SIGNPATH_PROJECT_SLUG` | variable | `goat2` |
| `SIGNPATH_SIGNING_POLICY_SLUG` | variable | `test-signing` during onboarding, `release-signing` once the certificate is issued |

What a run does:

| Configuration | Dry run (`goat2-dryrun-v*` tag, or dispatch without publish) | Published release |
|---|---|---|
| `GOAT2_SIGNPATH_ENABLED` not `on` | unsigned, no SignPath step runs | unsigned, no SignPath step runs |
| on, but the token or a variable is missing or malformed | unsigned, with a warning | unsigned, with a warning |
| `test-signing` (any policy other than `release-signing`) | test-signed; verified for test trust | unsigned, with a notice: a test certificate never ships |
| `release-signing` | signed and verified as trusted | signed and verified as trusted |

Malformed means an organization ID that is not a GUID or a slug outside `[a-z0-9-]`; those values reach a step
output and the SignPath API, so the plan refuses them instead of passing them through. Dry runs never reach the
`publish` job, so test-signed files exist only as short-lived workflow artifacts.

When signing is on, the `desktop_other` timeout grows from 120 to 180 minutes: each Windows leg sends up to three
signing requests, each SignPath step gives up after 15 minutes (840 s of waiting), after which the leg ships that part
unsigned, and the second `makensis` run (about 9 minutes for Stable's solid lzma) and the uploads need room too.

## SignPath project setup

1. **Apply to SignPath Foundation** for the open source program with the public repository (`goat-si/goat`, branch
   `goat2`). Foundation requires a code signing policy page and the attribution "Free code signing provided by
   SignPath.io, certificate by SignPath Foundation" on the download page, naming the committers, reviewers and approvers.
   That page is [`docs/security/code-signing.md`](../security/code-signing.md), linked from the root `README.md`.
2. **Create the project** `goat2` with the GitHub repository as its source, and link the trusted build system
   **GitHub.com** (SignPath's GitHub Actions connector). Foundation signs only artifacts the connector can trace to a
   GitHub-hosted run of this repository; both Windows legs run on GitHub-hosted runners (`windows-2025`,
   `windows-11-arm`). Their Rust binaries must not come from a self-hosted job either: release run 48600638482
   had all six requests refused with "At least one job that had an impact on the artifact creation was executed on a
   non-github-hosted runner" because the Windows legs packaged binaries cross-built on lidge. With
   `GOAT2_SIGNPATH_ENABLED` on, `host_xbuild` therefore cross-builds the Windows binaries on hosted `ubuntu-24.04` (with
   `LIDGE_RUNNERS` off the Windows legs build them natively). SignPath's policy reference words the rule as "all jobs
   of the workflow", and the same run still has self-hosted jobs (`linux-x64` and the `linux-arm64` cross-build on
   lidge, macOS on the Mac Studio). If a signed run is refused again with that message, those jobs count too, and the
   Windows legs need a GitHub-hosted-only workflow run of their own.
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

With `SIGNPATH_SIGNING_POLICY_SLUG=test-signing` and signing on, start a dry run: dispatch **GOAT 2 Release** on
`goat2` with publish off, or push a `goat2-dryrun-v<version>` tag. Both Windows legs send their three requests
with the test certificate, verify the signatures with test trust (the self-signed test root is untrusted on the runner,
so a hash-valid signature with status `UnknownError` or `NotTrusted` passes, `HashMismatch` never does), install and
smoke-test the signed installer, and keep the result as the `win-<arch>-assets` workflow artifact for three days.
Each step summary lists what was signed and the reason for anything that shipped unsigned. That run is the evidence
SignPath asks for before it issues the Foundation certificate.

## Switching to the production certificate

Once SignPath issues it, set `SIGNPATH_SIGNING_POLICY_SLUG` to `release-signing`; no workflow change is needed.
Every release, dry runs included, then sends six signing requests (three per Windows leg), and an approver must
approve each in [app.signpath.io](https://app.signpath.io) within 15 minutes of its submission. The first-party
binaries of both legs are submitted first, the desktop exe and the installer follow packaging. An unapproved request
times out and that part ships unsigned. To stop signing at any time, set `GOAT2_SIGNPATH_ENABLED` to anything other than
`on`.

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
- Releases published before signing is switched on stay unsigned; the workflow never rewrites a published release.
- A double fault is not covered: if a swap or an installer rebuild fails and restoring the original copy then fails as
  well (a full disk, say), the leg reports the part unsigned, but the file in place may be damaged, and the verify step
  then fails the leg.
- The release page does not state yet whether a release's Windows files were signed. opencodex records a per-file
  outcome bound to the file's SHA-256 and prints it in the release notes (`scripts/ci/windows-signing-outcome.sh`);
  lifting that is a follow-up once signing is live.
- A signed file can still meet SmartScreen reputation warnings until the certificate builds reputation.

## Code

- `scripts/release/windows-signing.ts`: `plan`, `stage`, `apply`, `rebuild-installer`, `verify`; tests in
  `scripts/release/windows-signing.test.ts`.
- `scripts/release/package-platform-release.ts`: `--windows-stage-dir` (test in `package-windows-stage.test.ts`).
- `scripts/release/verify-release-artifacts.ts`: `--expect-authenticode`, `--authenticode-scopes` (test in
  `verify-release-artifacts.test.ts`).
- `.github/workflows/goat2-release.yml`: the signing steps of `desktop_other`, pinned to
  `signpath/github-action-submit-signing-request@a2c5b60d9c75f073142b653c354b632eedce097b` (v3.2) and the repository's
  existing `actions/upload-artifact` pin.
