# Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).

GOAT 2's Windows release files are Authenticode-signed through the SignPath Foundation program for open source
projects. Signing is opt-in in the release workflow and rolls out once SignPath Foundation issues the project
certificate; releases published before that stay unsigned. How the workflow signs, and how to turn it on or off, is in
the maintainer runbook [`docs/operations/windows-signpath.md`](../operations/windows-signpath.md).

## Team roles

- Committers and reviewers: [lidge-jun](https://github.com/lidge-jun)
- Approvers: [lidge-jun](https://github.com/lidge-jun)

Every change reaches the `goat2` branch through a pull request in this repository. Each signing request needs the
manual approval of an approver in SignPath before it is signed with the Foundation certificate: one approval per
request, and a release sends up to six (three per Windows architecture). Test runs use SignPath's test certificate,
which needs no approval and never signs a published release.

## What is signed

Only files built from this repository's source code by its GitHub Actions release workflow
(`.github/workflows/goat2-windows-release.yml`, a run in which every job runs on a GitHub-hosted runner, started by
the release workflow `.github/workflows/goat2-release.yml`) are submitted for signing. SignPath's GitHub Actions connector traces every
signing request back to that workflow run and its commit; nothing built on a personal machine is submitted. The
signed files are:

- the first-party executables: `goat2-host.exe`, `goat2.exe`, `goat2-acp-mcp-bridge.exe`, `goat2-screen-cell.exe`,
  `aside-acp.exe`, and the Pen 2 node under its two names, `goat2-pen.exe` and `goat2-pen-rust.exe`;
- the desktop app executable (`GOAT 2.exe`, or `GOAT 2 (Nightly).exe`), if SignPath Foundation allows it. The release
  build makes it from Electron's prebuilt `electron.exe`, renamed, with GOAT 2's fuses and app archive integrity
  written in, so it is not compiled from this repository's source. If the Foundation certificate may not sign it, it
  ships unsigned inside a signed installer;
- the NSIS installer, `GOAT-2-<channel>-<version>-<sha12>-win-<arch>-setup.exe`.

`Uninstall.exe`, which the installer writes at install time, stays unsigned. Third-party files that ship with GOAT 2
(Electron's own DLLs, ONNX Runtime, conpty, `hc.exe` and `cua-driver*.exe`) are never
signed with the project certificate; they keep their upstream form.

A signing problem does not stop a release. A request that fails, is not approved in time, or comes back with a
signature that does not verify leaves that file unsigned, and the release ships it unsigned. A signed file replaces
the unsigned one only after its signature verified. If a file that was reported signed fails the final release
verification, that Windows build fails rather than shipping it.

## Privacy

GOAT's privacy policy: [https://trygoat.ai/privacy-policy/](https://trygoat.ai/privacy-policy/).

## Verifying a signature

In PowerShell, on a downloaded file:

```powershell
Get-AuthenticodeSignature .\GOAT-2-<channel>-<version>-<sha12>-win-x64-setup.exe | Format-List Status, SignerCertificate, TimeStamperCertificate
```

A signed release reports `Status: Valid`, a signer certificate subject of `CN=SignPath Foundation` and a timestamp
certificate. In Windows Explorer the same shows under the file's Properties > Digital Signatures. Every release file
also has its SHA-256 in the release's `SHA256SUMS`.

Report a file that claims to be GOAT 2 but fails this check through GitHub's private vulnerability reporting on this
repository (its Security tab).
