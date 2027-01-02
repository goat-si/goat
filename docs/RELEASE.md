# GOAT 2 Release Guide

GOAT 2 builds, verifies, and publishes cross-platform release artifacts (macOS arm64, Linux x64/arm64, Windows x64/arm64) to the public distribution repository **`goat-si/goat2-releases`**. All release variables, tags, feeds, and signing assets are independent of GOAT v1 (`goat-si/goat-releases`).

## Release Channels

All three macOS desktop channels are isolated by bundle ID, URL scheme, data directory, and host port so they can be installed and run side by side on the same Mac.

| Channel | App Name | Bundle ID | URL Scheme | Data Directory | Host Port | Update Feed URL |
| --- | --- | --- | --- | --- | --- | --- |
| **Dev** | `GOAT 2 (Dev)` | `si.goat.goat2.dev` | `goat2-dev://app` | `~/.goat2-dev` | `3873` | `none` |
| **Nightly** | `GOAT 2 (Nightly)` | `si.goat.goat2.nightly` | `goat2-nightly://app` | `~/.goat2` (Release Pen channel) | `3874` | `https://raw.githubusercontent.com/goat-si/goat2-releases/main/feeds/nightly.json` |
| **Release (stable)** | `GOAT 2` | `si.goat.goat2` | `goat2://app` | `~/.goat2-release` (Release Pen channel) | `3875` | `https://raw.githubusercontent.com/goat-si/goat2-releases/main/feeds/latest.json` |

## Supported Platforms & Runner Routing

Every nightly and stable release builds all 5 OS/architecture targets from the exact immutable `goat2` commit SHA:

| Target | Job | Rust Target | Runner | Desktop Signing Policy |
| --- | --- | --- | --- | --- |
| `darwin-arm64` | `desktop_mac` | `aarch64-apple-darwin` (native `arm64`) | `[self-hosted, macOS, ARM64, goat, mac-studio]` | Developer ID (`U9ATA49N28`) signed, Apple notarized, and stapled |
| `linux-x64` | `desktop_other` | `x86_64-unknown-linux-gnu` | `["self-hosted","linux","x64","lidge"]` when `vars.LIDGE_RUNNERS == 'on'`, else `ubuntu-24.04` (exact v1 `goat-ci.yml:117` fallback rule) | Unsigned (`GOAT_DESKTOP_SIGNED=false`, matching v1 `goat-nightly.yml:379,722`) |
| `linux-arm64` | `desktop_other` (Rust host binaries from `host_xbuild` on lidge when `vars.LIDGE_RUNNERS == 'on'`) | `aarch64-unknown-linux-gnu` | `ubuntu-24.04-arm` | Unsigned (`GOAT_DESKTOP_SIGNED=false`) |
| `win-x64` | `desktop_other` (Rust host binaries from `host_xbuild` on lidge when `vars.LIDGE_RUNNERS == 'on'` and `vars.GOAT2_WINDOWS_HOSTED_XBUILD` is not `off`); with `vars.GOAT2_SIGNPATH_ENABLED == 'on'` `desktop_windows` of the GitHub-hosted-only `goat2-windows-release.yml` run (host binaries cross-built on hosted `ubuntu-24.04`) | `x86_64-pc-windows-msvc` | `windows-2025` | Unsigned NSIS setup (`GOAT_DESKTOP_SIGNED=false`, matching v1 `goat-nightly.yml:379,722`); opt-in SignPath Authenticode signing, off by default ([windows-signpath.md](./operations/windows-signpath.md)) |
| `win-arm64` | `desktop_other` (Rust host binaries from `host_xbuild` on lidge when `vars.LIDGE_RUNNERS == 'on'` and `vars.GOAT2_WINDOWS_HOSTED_XBUILD` is not `off`); with `vars.GOAT2_SIGNPATH_ENABLED == 'on'` `desktop_windows` of the GitHub-hosted-only `goat2-windows-release.yml` run (host binaries cross-built on hosted `ubuntu-24.04`) | `aarch64-pc-windows-msvc` | `windows-11-arm` | Unsigned NSIS setup (`GOAT_DESKTOP_SIGNED=false`); opt-in SignPath Authenticode signing, off by default |

Each `desktop_other` matrix leg builds with an explicit `--target <rust_target>`, verifies packaged binary architectures and updater public keys via `scripts/release/verify-release-artifacts.ts platform` (including `--expect-public-key-file`), runs a real silent NSIS install + `--staged-app-dir` inspection + installed `goat2-host.exe`/`goat2.exe` smoke + silent uninstall on Windows, and extracts/verifies the Linux desktop tarball (ELF `e_machine`, `.desktop` wrapper, bundled `resources/release-public-key.pem`, and host binary smoke).

With `LIDGE_RUNNERS` on, the `host_xbuild` job cross-builds the Rust host binaries of `win-x64` and `win-arm64` (pinned `cargo-xwin`, static CRT) and `linux-arm64` (`cargo zigbuild`, glibc 2.28) with the same command, `GOAT2_BUILD_*` and path remapping, and fails on dynamic CRT imports, a missing embedded `goat2-host` manifest or any absolute build-runner path. `linux-arm64` always cross-builds on lidge, and so do the Windows targets while SignPath signing is off, unless `GOAT2_WINDOWS_HOSTED_XBUILD` is `off`. With `GOAT2_SIGNPATH_ENABLED` `on` the Windows legs leave the release run: SignPath Foundation signs only for a workflow run whose every job ran on a GitHub-hosted runner (release run 48600638482 had every Windows signing request refused), so job `windows_signpath` dispatches `.github/workflows/goat2-windows-release.yml` on the release commit, where the Windows host binaries cross-build on hosted `ubuntu-24.04` with the same steps and the legs package, sign and verify on `windows-2025` / `windows-11-arm`; `windows_signpath` verifies each leg's SHA-256 handoff manifest and hands the files to `assemble` ([windows-signpath.md](./operations/windows-signpath.md)). `win-arm64` compiles its C dependencies with the clang driver over the same xwin SDK (ring 0.17 needs plain clang on that target, and psm preprocesses its aarch64 assembly only for a non-MSVC compiler); a small `clang` shim translates cargo-xwin's clang-cl include flags. Those three `desktop_other` legs skip their own Rust build, wait (bounded, 120 minutes) for their artifact after the rest of their preparation, then package, verify and smoke-test it on the real runner as above; the other legs do not wait for a cross-build. If a cross-build fails, rerun it or set `LIDGE_RUNNERS` to `off` to build every leg natively. With `GOAT2_WINDOWS_HOSTED_XBUILD` `off` the Windows hosts compile on their own runner in either run. A dispatch that builds an older commit takes the check of `goat2-host`'s version (`apps/desktop/scripts/write-build-info.ts`) from the dispatched workflow's commit; the Windows run of a signed release always uses the release commit's own files.

## Tags, Titles, Prerelease Flags, and Artifact Naming

Desktop installers and release manifests carry both `<channel>` (`nightly` or `stable`) and the 12-character `goat2` commit SHA (`<shortSha> = <sha>.slice(0, 12)`). Headless server core archives use the exact platform filenames expected by `install-goat2-server.sh` and `install-goat2-server.ps1`:

- **Tags**:
  - Nightly: `goat2-v<X.Y.Z>-nightly.<YYYYMMDD>.<N>` (or `goat2-v<X.Y.Z>-nightly.<N>`)
  - Stable: `goat2-v<X.Y.Z>` (annotated tag carrying `Promoted-From: <nightly-tag>` trailer)
  - Dry-run: `goat2-dryrun-v<X.Y.Z>[-nightly.<YYYYMMDD>.<N>]` (runs the full cross-platform build/sign/notarize/assemble pipeline and **never** publishes)
- **GitHub Release Titles & Flags**:
  - Nightly (`prerelease: true`, `make_latest: "false"`): `GOAT 2 Nightly <version> (<shortSha>)`
  - Stable (`prerelease: false`, `make_latest: "true"`): `GOAT 2 <version> (<shortSha>)`
- **Required Release Assets** (indexed and verified in `SHA256SUMS`, which is published with its detached Ed25519 signature `SHA256SUMS.sig`; ML-DSA-65 requirements are below):
  - **Desktop**:
    - `GOAT-2-<channel>-<version>-<shortSha>-darwin-arm64.dmg`
    - `GOAT-2-<channel>-<version>-<shortSha>-darwin-arm64.zip`
    - `GOAT-2-<channel>-<version>-<shortSha>-linux-x64.tar.gz`
    - `GOAT-2-<channel>-<version>-<shortSha>-linux-arm64.tar.gz`
    - `GOAT-2-<channel>-<version>-<shortSha>-win-x64-setup.exe`
    - `GOAT-2-<channel>-<version>-<shortSha>-win-arm64-setup.exe`
    - Every desktop bundle and server archive carries the Pen 2 node `goat2-pen-rust` (`.exe` on Windows, Release Pen channel) in the folder of the `goat2-host` that runs it: `Contents/Resources/bin/` in the macOS app, `resources/bin/` in the Linux tarball and the Windows install, the archive root in a server archive. `goat2-host` looks for it there first. `scripts/release/build-pen-rust.sh` builds it in a cargo invocation of its own with `GOAT2_PEN_VERSION=<version>` (an unstamped build says `pen dev` and is refused): natively on macOS (handed to `build-dev-app.sh` as `GOAT2_PEN_RUST_BIN`, signed, sealed and notarized with the app), with `cargo zigbuild` against glibc 2.28 on Linux, and with `cargo-xwin` and the static CRT on Windows (the `aux`/`all` part of `host_xbuild`). While the SignPath run builds Windows natively, its job `pen_windows` builds it beside the legs, which check it before signing ([windows-signpath.md](./operations/windows-signpath.md#the-rust-pen-job)). The packagers and `verify-release-artifacts.ts` check signature and hardened runtime, architecture, mode, `pen <version>` and, on Windows, the forbidden imports. The Ubuntu 22.04 job runs it and checks that it needs no glibc newer than 2.28. The Dev app (`--channel dev`) bundles no Pen node.
    - The macOS app, the Linux desktop bundle and the Linux and macOS server archives carry the sandbox launcher `goat2-sandbox-exec` beside `goat2-host`, built in the same Cargo call. The packagers and `verify-release-artifacts.ts` refuse a build without it. `requiredServerArchiveEntries` does not list it, so an older archive still installs. Windows has none. `workflow.run` needs it, and so does the Vault fence around Codex sessions with full access, which is off by default.
    - `goat2-pen` beside it is a copy of `goat2-pen-rust` ([devlog](https://github.com/goat-si/goat/blob/1ad71be510c6b7b8072777bd2a71d084daf40bd5/docs/design/devlog/2026-12-27-pen-go-retirement-4c-part3.md)). It is the command people and scripts run, and every updater and installer up to 0.1.0 refuses a server archive without it as a regular file, so it stays in `requiredServerArchiveEntries`. The packagers write it from `goat2-pen-rust`, and the verifiers refuse a Linux or Windows bundle or a server archive where the two differ. In the macOS app each is signed on its own.
    - Every desktop bundle and server archive carries `THIRD-PARTY-NOTICES.txt` (the macOS app in `Contents/Resources`, the others in `resources/`, the archives at their root), and the release page has it too. It lists the npm packages of the web and desktop apps, the Rust crates the shipped binaries link, and the assets of `third-party-licenses.config.json`. The job `third_party_notices` makes it once with `scripts/release/third-party-notices.ts` and every packaging job downloads it. A package without a license text stops the release. The packagers and `verify-release-artifacts.ts` require the file. A Dev app does not carry it. `requiredServerArchiveEntries` does not list it, so an older archive still installs and an older host still takes a new one ([devlog](https://github.com/goat-si/goat/blob/1ad71be510c6b7b8072777bd2a71d084daf40bd5/docs/design/devlog/2026-12-25-p2-03-desktop-rollout-notices-macos.md)).
  - **Server core** (each archive bundles the full runtime inventory installed by `install-goat2-server.{sh,ps1}`: `goat2-host`, `goat2`, `goat2-acp-mcp-bridge`, `goat2-screen-cell`, and the Pen 2 node `goat2-pen-rust` and its copy `goat2-pen` (`.exe` on Windows), plus herdr-core `hc`, ONNX Runtime (Linux/Windows), `release-public-key.pem`, `LICENSE`, `NOTICE`, and `runtime-manifest.json`, whose `binaries` lists the four binaries and `goat2-pen`; the full list is `requiredServerArchiveEntries` in `scripts/release/release-types.ts`, and the packager, the verifier, both installers and the host updater refuse an archive without any of it. New archives also carry the Aside bridge `aside-acp`, see `releaseServerArchiveEntries` there):
    - `goat2-host-darwin-arm64.tar.gz`
    - `goat2-host-linux-x64.tar.gz`
    - `goat2-host-linux-arm64.tar.gz`
    - `goat2-host-windows-x64.zip`
    - `goat2-host-windows-arm64.zip`
  - **Metadata, update feeds, checksums, and installers**:
    - `goat2-release-manifest-<channel>-<version>-<shortSha>.json`
    - `latest` (plain-text `<tag>\n` pointer; also synced to `latest` on `goat-si/goat2-releases` `main` for stable releases)
    - `nightly.json` (nightly) or `latest.json` (stable) — Ed25519-signed desktop update feed, also synced to `feeds/<channel>.json` on `goat-si/goat2-releases` `main`
    - `host-nightly.json` (nightly) or `host-latest.json` (stable) — headless server feed, also synced to `feeds/host-<channel>.json` on `goat-si/goat2-releases` `main`
    - `install-goat2-server.sh` and `install-goat2-server.ps1` — also synced to `goat-si/goat2-releases` `main` (skipping unchanged blobs via Git blob SHA-1)
    - `goat-browser-bridge.zip` — the GOAT Browser Bridge extension, the same file the Chrome Web Store gets (`pnpm --filter @goat2/chrome-extension package:cws`). `assemble` refuses a full release without it and lists it in the release manifest and `SHA256SUMS`. Every desktop bundle carries a copy in its resources folder, from which Settings saves the unpacked extension. A server install has none and downloads this asset of its own release, checked against the signed `SHA256SUMS`.
    - `goat2-web-dist-<shortSha>.tar.gz` — the web build, which a Stable promotion reuses ([stable-promotion-and-rollback.md](./operations/stable-promotion-and-rollback.md))
    - `LICENSE` and `NOTICE`
    - `release-public-key.pem` — standalone Ed25519 public key matching the key in the packaged runtimes
    - `SHA256SUMS` and `SHA256SUMS.sig` (detached Ed25519 signature over `SHA256SUMS`, required on all production publishes and consumed by `crates/goat2-host-service/src/update.rs`)
    - `SHA256SUMS.mldsa65.sig` (FIPS 204 ML-DSA-65 signature over the same `SHA256SUMS` bytes, context `goat2-release-sha256sums-v1`, one line of canonical base64): made exactly when the release commit carries the ML-DSA-65 public key (section 6), required on every stable publish, and never dropped once a channel shipped one. Hosts built with that key verify it whenever it is published; stable hosts (and hosts set to `require`) refuse a release without it (section 6). Older hosts never ask for it.

- **Delta patches** (optional, listed in `SHA256SUMS` when published):
  - `<asset>.from-<earlier tag>.g2dt` turns a server archive or Desktop installer of an earlier release of the same channel into this release`s file. `scripts/release/release-deltas.ts` (run by `assemble`) makes one from each of the newest earlier releases, leaves out any that is larger than 70% of the full file, and rebuilds every other one with the code Desktop ships before it is published.
  - `delta-manifest-<os>-<arch>.json` names the patches of one platform. Its canonical bytes are signed with the Ed25519 release key and, when `SHA256SUMS` is, with ML-DSA-65 (context `goat2-release-delta-manifest-v1`). It expires 365 days after the build, like the desktop feed.
  - Hosts and Desktop fall back to the full file when a patch or manifest is missing or damaged. A manifest that is there but fails its signature, expiry, version, platform or URL check stops the update on a machine that has a base for it. To withdraw patches, delete the manifest from the release.

### Verify a release download

Download the artifact, `SHA256SUMS`, `SHA256SUMS.sig` and `release-public-key.pem` from the official release. The release notes list the SHA-256 of the PEM file. For independent verification, compare the downloaded key with a release key you already trust. For older releases that use the checked-in [Ed25519 release key](../apps/desktop/resources/release-public-key.pem), get the PEM from the release's source commit.

Use OpenSSL 3 (on macOS, the `openssl@3` package provides it). Verify the signature over the exact bytes of the checksums file before checking the artifact hash.

```sh
openssl base64 -d -in SHA256SUMS.sig -out SHA256SUMS.sig.raw &&
  openssl pkeyutl -verify -pubin -inkey release-public-key.pem -rawin -in SHA256SUMS -sigfile SHA256SUMS.sig.raw
```

After the signature verifies, run `shasum -a 256 -c SHA256SUMS --ignore-missing` on macOS or `sha256sum -c SHA256SUMS --ignore-missing` on Linux from the download directory. Confirm that the output includes `OK` for your artifact.

### Start the Linux desktop

Extract the desktop tarball as your normal user. From the extracted directory, run `./goat2-desktop-nightly.sh` for Nightly or `./goat2-desktop.sh` for stable.
The first launch registers the app in your desktop menu and associates its GOAT links with the extracted launcher. If you move the folder, run the launcher again to update those paths.

On minimal Ubuntu, install the runtime libraries before opening the launcher. On Ubuntu 22.04:

```sh
sudo apt install libglib2.0-0 libgtk-3-0 libnss3 libnspr4 libdbus-1-3 libatk1.0-0 \
  libatk-bridge2.0-0 libatspi2.0-0 libx11-6 libxcb1 libxcomposite1 libxdamage1 libxext6 \
  libxfixes3 libxrandr2 libgbm1 libdrm2 libxkbcommon0 libatomic1 libasound2
```

On Ubuntu 24.04:

```sh
sudo apt install libglib2.0-0t64 libgtk-3-0t64 libnss3 libnspr4 libdbus-1-3 libatk1.0-0t64 \
  libatk-bridge2.0-0t64 libatspi2.0-0t64 libx11-6 libxcb1 libxcomposite1 libxdamage1 libxext6 \
  libxfixes3 libxrandr2 libgbm1 libdrm2 libxkbcommon0 libatomic1 libasound2t64
```

The launcher uses Electron’s normal sandbox when the bundled helper is configured or the user can create namespaces. If the helper is unavailable (also on a `nosuid` mount, where it cannot run as root) and the user namespace probe fails, the launcher prints a warning and starts Electron with `--no-sandbox`. Chromium renderer processes then run without sandbox isolation. If the system lacks the util-linux `unshare` command, the launcher lets Electron attempt normal sandboxed startup.

While the app runs without the sandbox, Settings › Security & System shows it with the command that sets up the helper:

```bash
sudo chown root:root '<app folder>/chrome-sandbox' && sudo chmod 4755 '<app folder>/chrome-sandbox'
```

Quit GOAT and open it again afterwards. An in-place update replaces the helper with the copy from the archive, because the updater does not run as root. Run the command again when Settings says an update replaced it.

The built-in browser asks once before it opens pages from other computers without the sandbox, for people and for agents. Until someone at that computer answers, those pages wait. After Cancel they are refused until the person presses Reload on a refused page, which asks again. Pages on this computer (loopback addresses) never ask. The answer is kept until the app starts with a sandbox.

The launcher saves `NODE_EXTRA_CA_CERTS` as `GOAT2_PRESERVED_NODE_EXTRA_CA_CERTS`, because Electron removes the variable before the app runs. The app gives the path to the host and to agents, and an in-place update passes it on to the restarted launcher.

### Headless Server Installer Commands & Runtime Inventory

`install-goat2-server.sh` and `install-goat2-server.ps1` unpack the platform server core archive (`goat2-host-<os>-<arch>.{tar.gz,zip}`), verify the Ed25519 signature of `SHA256SUMS` and the archive's SHA-256 in it, and install the complete GOAT 2 host runtime inventory (`goat2-host`, `goat2`, `goat2-acp-mcp-bridge`, `goat2-screen-cell` and the Pen 2 node `goat2-pen`, `.exe` on Windows, with `hc`) into the versioned prefix directory with `goat2-host` / `goat2` launchers. `goat2-pen` stays in the version folder beside `goat2-host` (no launcher on PATH, so a separately installed Pen 2 in `~/.local/bin` is never replaced); `goat2-host` runs that copy for the node in `<data dir>/pen`, and `--join <code>` joins with it (falling back to a `goat2-pen` on PATH only for a `--binary` install). Host self-updates (`crates/goat2-host-service/src/update.rs`) verify the same signature, and the ML-DSA-65 one as section 6 describes. The installers do not check ML-DSA-65.

Standalone Pen 2 installers: `pen/scripts/build.sh` publishes a release for the Pen download relay. It takes the release's own `goat2-pen-rust` binaries and `THIRD-PARTY-NOTICES.txt`, and writes `dl/<version>/goat2-pen-rust-<os>-<arch>[.exe].gz`, `SHA256SUMS` signed with the release Ed25519 key, `NOTICE`, `install.sh` and `install.ps1`. The installers put `goat2-pen-rust` and the command `goat2-pen` in place and take `--join`, `--login` and `--up`. There is no build for Macs with an Intel processor. `scripts/release/pen-install-trust.test.ts` checks the script and `install.sh`. Publishing to the relay is a separate owner step.

- **macOS (arm64) & Linux (x64, arm64)**:

```bash
curl -fsSL https://raw.githubusercontent.com/goat-si/goat2-releases/main/install-goat2-server.sh | sh -s --
```

The shell installer defaults to Stable. Add `--channel nightly` after `sh -s --` to install Nightly.

Before it downloads the archive, the shell installer checks the Ed25519 signature of `SHA256SUMS` against the release key it carries. It uses OpenSSL 3 or later, else Python 3 with the `cryptography` package, else its own verifier in Perl 5, which macOS and most Linux systems include. With none of them it stops, because a checksum without a verified signature is never enough. The standalone Pen 2 `install.sh` does the same. The PowerShell installer checks that signature too, with a verifier of its own. Reading the release feed needs Python 3, `jq` or Perl with `JSON::PP`.

- **Windows (x64, arm64 — PowerShell)**:

```powershell
iwr -useb https://raw.githubusercontent.com/goat-si/goat2-releases/main/install-goat2-server.ps1 -OutFile install-goat2-server.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File .\install-goat2-server.ps1
```

Windows client editions default to the `Restricted` execution policy, which refuses to run a downloaded `.ps1` by name; `-ExecutionPolicy Bypass -File` applies to this one process only (docs/design/windows-landmine-audit.md, execution-policy-file-block).

The command installs Stable. Add `-Channel nightly` to install Nightly.

On Windows the GOAT 2 data folder (`GOAT2_DATA_DIR`, or `goat2-host --data-dir`; default `%USERPROFILE%\.goat2`) must be on a local NTFS or ReFS drive. On a FAT32/exFAT volume or a network share the thread store cannot trust file ids, so it refuses thread writes with a message naming the volume, and `host.diagnostics` reports `dataDirVolume` from the start (docs/lanes/goat2_win_store_identity.md).

A local `--archive` installs into `versions/<version>` named by the `version` field of the archive's `runtime-manifest.json`, and `--binary` by the version `goat2-host version` reports (the name the host's self-updater uses), unless `--version` is given. An archive without a manifest needs `--version`. After starting a host the installer waits `--start-timeout` seconds (default 60) for it to answer.

#### macOS: one path for Full Disk Access and other permissions

macOS keeps Full Disk Access, Screen Recording and Accessibility for a command-line program by its resolved path and its code signature. So the launchd service never runs a `versions/<version>` folder: it runs `~/.local/share/goat2-host/current/<label>/goat2-host` (`<label>` is `si.goat.goat2.host` for the default data folder; `goat2-host service status` shows the path as `registeredExe`), a real copy of the active version that APFS clones for free. An update copies the new version beside it, swaps the two folders in one atomic rename while the service is stopped, keeps the replaced copy in `previous/<label>/`, and swaps it back if the new version does not start. Grant permissions to that path once and they hold across updates of release builds, which are all signed with the same Developer ID requirement (`identifier "goat2-host"`, team `U9ATA49N28`). Ad-hoc signed dev builds (`0.0.0+<sha>`) get a new signature with every build, so macOS asks again after each one. A service installed before this layout moves to the stable path on its next update or `service install`; grant its permissions once more after that.

#### Linux without a systemd user manager (containers, cloud VMs)

Where `goat2-host service status` reports `user-manager-unavailable` (containers whose PID 1 is not systemd, such as Cursor Cloud VMs), the installer registers no service. It writes `~/.local/share/goat2-host/keepalive.sh` and starts it with `setsid`; it needs `setsid` and `flock` (util-linux). Every 30 seconds the keepalive runs `goat2-host status --data-dir <dir>` and starts `goat2-host serve` when no host answers. It never starts the Pen 2 node, because a `goat2-pen up` racing a `goat2-pen leave` would found a new mesh.

One keepalive serves one prefix. Installs into a prefix take turns on `keepalive.install.lock`, so while a keepalive runs, an install for another `--data-dir` is refused and an install for the same one reuses it. A reused keepalive looks again within its 30 s interval, so the installer then waits 30 s longer than `--start-timeout`. `goat2 uninstall` and `goat2 machines decommission` end the keepalive before the host and delete `keepalive.sh`, so a boot hook that runs it starts nothing; both refuse when the process in `keepalive.pid` cannot be shown to be this keepalive. To only stop the keepalive, run `kill $(cat ~/.local/share/goat2-host/keepalive.pid)`; to stop only the host, run `goat2-host stop`, and the keepalive starts it again with the current launcher.

Nothing starts the keepalive again after the machine restarts or the VM is rebuilt:

- **The home folder survived** (a restart, or a rebuild that keeps the disk): start the keepalive again and check the host.

  ```sh
  setsid ~/.local/share/goat2-host/keepalive.sh </dev/null >/dev/null 2>&1 &
  sleep 5; goat2-host status
  ```

  A second copy exits at once when one already holds `keepalive.lock`, so the platform's boot or start hook may run this line every time.
- **The home folder was reset** (a rebuild from an image): rerun the installer with the same `--data-dir`. If the data folder was lost too, the host starts empty: pair it again and, if the machine was in a Pen 2 mesh, rerun the installer with `--join <code>` (it joins with the bundled `goat2-pen`).
- **Pen 2**: the keepalive never starts the Pen 2 node. If this machine is in a mesh, run `goat2-pen up` once the host answers.

### `trygoat.ai/download` API Contract

`trygoat.ai/download` resolves GOAT 2 downloads from `goat-si/goat2-releases` using the channel metadata above. It offers Stable first and links to Nightly. The earlier page `trygoat.ai/goat2-download` redirects to it. The pages are deployed outside this repository.

- **Stable (`channel=stable`)**: selects the latest published release with `draft == false` and `prerelease == false` (GitHub `/repos/goat-si/goat2-releases/releases/latest`, `make_latest: "true"`), or reads `feeds/latest.json` / `feeds/host-latest.json`.
- **Nightly (`channel=nightly`)**: selects the newest published release with `draft == false` and `prerelease == true` whose tag matches `goat2-v*-nightly.*`, or reads `feeds/nightly.json` / `feeds/host-nightly.json`.
- **Android**: links to the APKs of the `goat2-mobile-android-v*` releases (`si.goat.goat2.mobile`) and to the Google Play test. The early GOAT 2 Native app, which installs beside it, is under `goat2-native-android-v*`.
- **iPhone and iPad**: the App Store (`https://apps.apple.com/app/id6841968709`). Early versions are on TestFlight: the GOAT2 beta, `https://testflight.apple.com/join/zJ5YWq8h`, and `GOAT 2 Native`, `https://testflight.apple.com/join/z4zb74Ga`.
- Every desktop and server release title encodes `(<shortSha>)`, and every downloadable asset carries a verified SHA-256 digest in `SHA256SUMS`.

## Stable Promotion (Immutable-Commit Rebuild & No-Rebuild Promotion Ladder)

For the full **No-Rebuild Promotion Ladder (`Nightly -> RC -> Canary -> Stable`)**, fail-closed `GOAT2_STABLE_HOLD` and legacy `GOAT_STABLE_HOLD` guard, 24-hour soak gate + audited `hotfix_override`, monotonic updater serial enforcement, and **T+75m Emergency Rollback** runbook, see [docs/operations/stable-promotion-and-rollback.md](./operations/stable-promotion-and-rollback.md) (`.github/workflows/goat2-promote.yml`, `.github/workflows/goat2-rollback.yml`, `scripts/release/promotion-ladder.ts`, `scripts/release/rollback-stable.ts`).

Matching v1 `.github/workflows/goat-nightly.yml:9-15`, stable promotion builds from the exact promoted nightly's immutable git commit SHA rather than copying mutable GitHub Release assets:

- Both `nightly` and `stable` execute `prepare` -> `desktop_mac` + `desktop_other` -> `assemble` -> `publish` -> `mirror_public`. The last job puts a readable release page without files on `goat-si/goat`. If it fails, the release on `goat-si/goat2-releases` is not affected.
- When `channel == 'stable'`, `prepare` verifies that an annotated stable tag object points directly to commit `EVENT_SHA` (`.object.type == "commit"` and `.object.sha == EVENT_SHA`), resolves the exact promoted nightly tag from its `Promoted-From:` trailer (or `workflow_dispatch` `nightly_tag` input; if omitted, requires an unambiguous single published nightly matching `(<shortSha>)`), verifies it is a published non-draft prerelease for that commit, downloads its `goat2-release-manifest-nightly-*-<shortSha>.json` asset over HTTPS (without auth headers) to confirm `.commit == <full-40-char-sha>`, and passes `--promoted-from-tag` into `assemble`. `publish` repeats the manifest full-SHA verification before publishing.
- `desktop_mac` builds `GOAT 2.app` with `--channel stable --version "$VERSION"` on `mac-studio` so Stable gets its own `si.goat.goat2` bundle ID, `goat2://app` URL scheme, `~/.goat2-release` data directory, host port `3875`, unlocked `latest` update feed, and fresh Developer ID signature + Apple notarization — zero bundle/data collision with Nightly (`si.goat.goat2.nightly`, `3874`, `~/.goat2`) and zero trust in mutable release assets.

## Publish Safety Invariants

`scripts/release/publish-release.ts` enforces two strict safety invariants on `goat-si/goat2-releases`:

1. **Monotonic SemVer rollback protection**: Before creating or mutating any draft, release, or feed, `publish-release.ts` inspects all published non-draft releases of the same channel and fails closed if any newer SemVer release is already published. Identical-tag retries with byte-for-byte matching remote assets return `already-published` (and repair unsynced `main` feeds only while that tag remains the newest version of its channel).
2. **Publish live before syncing `main` feeds**: Draft assets are uploaded and verified, `publishDraft` transitions the release live and is confirmed non-draft via `getRelease`, and **only after the release is confirmed live** are `feeds/<channel>.json`, `feeds/host-<channel>.json`, `install-goat2-server.sh`, `install-goat2-server.ps1`, and (on stable) `latest` synced to `main`. Feeds never point at unpublished draft assets.

## Workflow Triggers

`.github/workflows/goat2-release.yml` supports two triggers:

1. **Tag push (`push.tags: ['goat2-v*', 'goat2-dryrun-v*']`)**:
   Per [GitHub Docs: Events that trigger workflows — `push`](https://docs.github.com/en/actions/using-workflows/events-that-trigger-workflows#push), pushing a tag executes the workflow file at that tagged commit. A tag push always publishes directly (`stage` is `stable`) and cannot carry a `hotfix_override`.
2. **Manual dispatch (`workflow_dispatch`)**:
   Inputs are `sha`, `channel`, `stage`, `version`, `nightly_tag`, `publish`, `highlights`, and `hotfix_override`. Dispatch it on a release tag (`--ref goat2-v<X.Y.Z>`, or a `goat2-dryrun-v*` tag without `publish`). On the branch `goat2` the run stops at `desktop_mac`, because the release environments admit only those tags. `sha` is not taken from the tag: without `sha` and `nightly_tag` the run builds the tip of `goat2`. Give a nightly its `version`; the default still starts at `0.1.0`, which `publish` refuses as superseded.

## Release Input Preflight

The first step of `prepare` runs `scripts/release/release-input-preflight.sh`. Within seconds it names everything that is
wrong with the tag or the dispatch inputs, all at once:

- the tag or version does not fit its channel, or a nightly names a day that does not exist
- `channel`, `stage`, `publish`, `sha` or `nightly_tag` has a wrong value
- `stage: rc`, `nightly_tag` or `hotfix_override` is given for a nightly, or the override is under 8 characters. Earlier
  runs ignored `stage` and the override there
- the run would publish, but `GOAT2_RELEASES_PUBLISH` is not `true`, or stable releases are on hold
- the commit is not on `goat2`. If GitHub does not answer within 3 seconds, the next step decides

The gates below still run after it and are the final word.

## Required Release Gates

Both `scripts/goat2-release.ts` (before tagging) and the hosted `ubuntu-24.04` `prepare` job (before scheduling any build runner) enforce gates fail-closed with no bypass flag, except for the 24-hour soak below:

1. **Ancestry on `goat2`**: `<sha>` resolves to a 40-character commit on `origin/goat2` (`compare/goat2...<sha>` is `behind` or `identical` with `ahead_by == 0`, plus local `git merge-base --is-ancestor` in `scripts/goat2-release.ts`).
2. **Exact-commit green full GitHub Actions `CI` run**: A completed, successful `ci.yml` workflow run on `goat-si/goat` for the exact `<sha>` where all 5 required jobs passed (`status == "completed"` and `conclusion == "success"`). Push and pull-request runs carry only the fast checks and never have these jobs, so only a dispatched `lane=full` run satisfies this gate (see [Full CI before a release](#0-full-ci-before-a-release)):
   - `Rust`
   - `Cross-platform` (Windows cross-lint, Windows unit tests, Windows Pen tests, macOS lint & tests)
   - `Web & Desktop`
   - `Web browser`
   - `Repo Hygiene`
3. **Additional local gates on a clean checkout at `<sha>`** (`scripts/goat2-release.ts`, `HEAD == <sha>`, clean working tree):
   - `cargo test --locked -p goat2-parity`
   - `pnpm -r typecheck`
   - `pnpm check:ratchets`
   - `web-flat-check`: `node apps/web/scripts/check-web-flat.mjs`
4. **Stable promotion gates** (when `--channel stable`):
   - Annotated stable tag object binds directly to commit `<sha>` (`.object.type == "commit"` and `.object.sha == <sha>`).
   - A published non-draft prerelease nightly on `goat-si/goat2-releases` matching `(<shortSha>)` (explicitly referenced via `Promoted-From:` tag trailer or `nightly_tag` input, or uniquely matched), whose `goat2-release-manifest-nightly-*-<shortSha>.json` asset verifies `.commit == <full-40-char-sha>`.
   - Both `GOAT2_STABLE_HOLD` and legacy `GOAT_STABLE_HOLD` are inactive.
   - Zero open issues labeled `release-blocker` on `goat-si/goat` (PRs excluded).
   - The nightly was published at least 24 hours ago. Only `prepare` checks this, and only a dispatch with `hotfix_override` (an incident and reason, at least 8 characters) waives it.
5. **No tag collision**: The target tag does not exist locally, on `origin`, or as a published release on `goat-si/goat2-releases`.

## Host Binary Size

The shipped Rust binaries are built for size on every OS. In `Cargo.toml`, `[profile.release]` sets `opt-level = "s"`, and
`[profile.release.package]` lists the CPU-heavy crates that keep opt-level 3: search, memory, embeddings, parsing, SQLite,
compression, cryptography, images, audio and QuickJS. Give a new crate of that kind a line there and one in
`[profile.release-mobile.package]`, which gives the phone library its own settings back. `goat2-host-cli` keeps opt-level 3 too.
Panics unwind: the host recovers from a panic in one task, and `panic = "abort"` would stop every running thread instead
(devlog `2026-12-27-host-size-opt-level-s`). Dev and test builds are not built for size. The devlogs named in this section are
no longer in the tree: `git show 1ad71be510c:docs/design/devlog/<name>.md`.
`scripts/release/host-size-budget.json` holds a ceiling in bytes for both binaries on each release target.

- Nightly and Stable builds for macOS arm64 get flags that shrink the unwind tables. Dev builds do not.
  `scripts/release/unwind-flags.sh` holds the flags, their off switch and why the other platforms do not get them
  (devlog `2026-12-27-release-unwind-tables`). The ceiling `goat2-host-eh-frame` fails a macOS nightly that lost them.
- What `goat2` must not pull in, each measured on linux-x64 (devlog `2026-12-26-cut6-cli-size`): the contract generator
  `goat2_contracts::codegen` (+52 MB, `goat2 schema` prints files that its build script packs), the decoder of
  `ClientFrame` (+7 MB, a command builds its frame and never reads one from JSON), and the `goat2_host` library
  (+15 MB of exception tables on Linux, `bin/goat2.rs` calls `goat2-host-cli`).
- Each release leg compares its binaries with the ceilings. A nightly over one fails. A stable build only warns, because
  it rebuilds a commit that a nightly already passed.
- The macOS release keeps the debug symbols of `goat2-host` as a workflow artifact, about 180 MB zipped with fat LTO. The
  build fails when they cannot name a source line (`scripts/release/check-host-dsym.sh`, devlog `2026-12-27-macos-dsym-line-numbers`).
- Ceilings only go down. After a nightly with smaller binaries, lower them from its server archive:
  `node scripts/release/host-size.ts check --target linux-x64 --bin-dir <folder> --form fat --tighten` sets each to the size plus 3%.
- To raise or remove one, add `Host-Size-Raise: <target>/<binary>: <reason>` to a commit message or the pull request
  text, for example `Host-Size-Raise: linux-x64/goat2-host: speech engine linked in`. Repo Hygiene refuses it otherwise.
  Keep the line in the squash commit message: the run after the merge reads only commits.
- macOS arm64 Nightly and Stable link `goat2-host` with fat LTO in a second step, `scripts/release/build-mac-host.sh`. The other
  binaries, Dev builds and Windows keep their LTO mode. One rustc needs about 32 GB, so the step waits up to 10 minutes
  for normal memory pressure and stops when pressure stays critical or swap grows fast. Nightly then builds the host with thin
  LTO and prints a warning, if at least 46 of the job's 200 minutes are left. Stable fails. `FAT_LTO_HOST` in
  `scripts/build-dev-app.sh` turns fat LTO off. `GOAT2_FAT_LTO_HOST` does it for one Nightly, and Stable refuses that variable
  (devlog `2026-12-27-host-fat-lto-macos`).
- Linux Nightly and Stable do the same in `scripts/release/build-linux-host.sh`, for x64 and arm64. Each leg peaks at about
  23 GiB. The two may run together, so a leg starts when 48 GiB are available, also within the limit of the runners' slice. It waits
  up to 10 minutes. After that Nightly builds in one step as before and prints a warning, and Stable fails. A GitHub-hosted runner
  with 16 GB is too small, so with `LIDGE_RUNNERS` off a Stable needs a commit whose `FAT_LTO_HOST` in that script is `off`.
  arm64 turns LLVM's machine outliner off, which lowers the peak from 41 to 18 GiB. That is an LLVM option without a stability
  promise, so measure it again when `rust-toolchain.toml` changes (devlog `2026-12-28-host-fat-lto-linux`).
- Those hosts have two ceilings: `goat2-host-fat` for the fat build and `goat2-host` for a thin one. The build records its form in
  `goat2-host.form` beside the binary. To lower them from a server archive, add `--form fat` or `--form thin` to `--tighten`.

## Repository Variables, Secrets, and Hardening (`goat-si/goat`)

### Repository Variables

| Variable | Effect |
| --- | --- |
| `GOAT2_RELEASES_PUBLISH` | Must be `'true'` to allow the `publish` job to run. Independent of v1's `GOAT_RELEASES_PUBLISH`. |
| `DELTA_PRIOR_RELEASES` | How many earlier releases of the channel `assemble` makes delta patches from: 3 when unset, at most 10. `0` downloads no earlier release and publishes no patches (the setting as of 2027-01-02). |
| `GOAT2_DESKTOP_ROLLOUT_HOURS` | How many hours a stable desktop version takes to be offered to every machine: a whole number up to 720. Unset or `0` offers it to all at once. The signed feed then carries `rollout: { from, until }` and each desktop takes the update at its own fixed moment in between. The window starts when `assemble` runs (`goat2-release.yml`) or at the promotion (`goat2-promote.yml`). Nightly, rc and canary feeds and rollbacks never carry one. Desktops older than this field ignore it and update at once. |
| `GOAT2_STABLE_HOLD`, `GOAT_STABLE_HOLD` | Either blocks Stable unless absent, empty, `false`, `0` or `off` after trimming and case folding. Use the first name for new holds. |
| `GOAT2_RELEASE_PUBLIC_KEY` | Ed25519 public key PEM bundled into packaged apps (`Contents/Resources/release-public-key.pem` on macOS, `resources/release-public-key.pem` on Linux/Windows) and verified via `--expect-public-key-file`. **Required for all production releases** (`dry_run == 'false'`) unless committed at `apps/desktop/resources/release-public-key.pem`; `desktop_mac` and `desktop_other` fail early before building if absent. The same public key is committed there (SHA-256 of its DER starts `34d5c0d985a1c0a0`; it verifies `SHA256SUMS.sig` of `goat2-v0.1.0-nightly.20261204.1`), so `scripts/build-dev-app.sh --channel nightly|stable` bundles it too and refuses to build without a key (`GOAT2_RELEASE_PUBLIC_KEY_FILE` overrides it). |
| `LIDGE_RUNNERS` | When `'on'`, routes `desktop_other` (`linux/x64`) to `["self-hosted","linux","x64","lidge"]` and cross-builds the `win-x64`, `win-arm64` and `linux-arm64` Rust host binaries (`host_xbuild`): on lidge, except the Windows targets on hosted `ubuntu-24.04` while `GOAT2_SIGNPATH_ENABLED` is `'on'`, and on their own Windows runner while `GOAT2_WINDOWS_HOSTED_XBUILD` is `'off'`; otherwise `linux/x64` falls back to hosted `ubuntu-24.04` and every leg builds its Rust host binaries natively. |

### Repository & Environment Secrets

| Secret | Scope / Job (Environment) | Purpose |
| --- | --- | --- |
| `GOAT2_STABLE_HOLD_READ_TOKEN` | Repository secret, read by the `publish` jobs | Source repository Variables read access only. Configure when the workflow token lacks that access. Live Stable publication stops if the repository variable list cannot be verified. |
| `GOAT_RELEASES_APP_ID` | Hosted `ubuntu-24.04` `publish` job only (`environment: goat2-release-publish`) | GitHub App ID for `actions/create-github-app-token@v3`, scoped strictly to `owner: goat-si`, `repositories: goat2-releases`. |
| `GOAT_RELEASES_APP_PRIVATE_KEY` | Hosted `ubuntu-24.04` `publish` job only (`environment: goat2-release-publish`) | GitHub App private key paired with `GOAT_RELEASES_APP_ID`. |
| `GOAT2_RELEASE_ED25519_PRIVATE_KEY` | Hosted `ubuntu-24.04` `assemble` job only (`environment: goat2-release-assemble`) | **Required for all production releases.** Ed25519 private key (PEM or base64 raw/PKCS8) used by `assemble` (`--signing-key-env GOAT2_RELEASE_ED25519_PRIVATE_KEY --require-feed-signature`) to sign desktop update feed entries and generate `SHA256SUMS.sig` (consumed by `crates/goat2-host-service/src/update.rs` and required by `publish-release.ts`). |
| `GOAT2_RELEASE_MLDSA65_PRIVATE_KEY` | Hosted `ubuntu-24.04` `assemble` job only (`environment: goat2-release-assemble`) | ML-DSA-65 private key (PKCS#8 PEM) that signs `SHA256SUMS.mldsa65.sig`. Used only when `crates/goat2-host-service/src/update/release-mldsa65-public-key.pem` is committed, and then required and checked against it (section 6). Ignored while that file is absent, so it may be set first. |

macOS Developer ID signing and Apple notarization run exclusively on the self-hosted Mac Studio runner (`[self-hosted, macOS, ARM64, goat, mac-studio]`), bound to `environment: goat2-release-mac` and using its local keychain and notary profile validated by `scripts/release/mac-runner-preflight.sh --ci`. No Apple signing secrets are stored in GitHub Actions. Release builds also stamp `GOAT2_BUILD_VERSION=<tag>` so `goat2-host version` matches the published `latest` pointer verbatim for signed `goat2-host update` remote staging.

### GitHub Environments, Runner Policy, and Tag Ruleset Hardening

- **Tag protection ruleset (BOTH tag families)**: `goat-si/goat` tag ruleset (`goat2 release tags`) covers **both** `refs/tags/goat2-v*` **and** `refs/tags/goat2-dryrun-v*` (restricting creation, updates, deletion, and force-updates to repository admins). Protecting `goat2-dryrun-v*` is mandatory because dry-run tags also schedule the self-hosted `goat-mac-studio` signing/notarization runner.
- **Self-hosted signing runner (`goat-mac-studio`)**: Registered as a repository-level runner on `goat-si/goat` (no organization runner group) with fork PR approval policy `all_external_contributors` and gated by `environment: goat2-release-mac` so untrusted pull requests cannot schedule jobs onto the signing keychain host.
- **GitHub Actions environments (`goat2-release-mac`, `goat2-release-assemble`, `goat2-release-publish`)**:
  - `.github/workflows/goat2-release.yml` binds `desktop_mac` to `environment: goat2-release-mac`, `assemble` to `environment: goat2-release-assemble`, and `publish` to `environment: goat2-release-publish`.
  - Deployment tag policies enforced on `goat-si/goat`:
    - **`goat2-release-mac`**: deployment tags `goat2-v*` and `goat2-dryrun-v*`.
    - **`goat2-release-assemble`**: deployment tags `goat2-v*` and `goat2-dryrun-v*`; holds `GOAT2_RELEASE_ED25519_PRIVATE_KEY` and `GOAT2_RELEASE_MLDSA65_PRIVATE_KEY` as environment secrets.
    - **`goat2-release-publish`**: deployment tags strictly `goat2-v*` (never `goat2-dryrun-v*`). (`GOAT_RELEASES_APP_ID` and `GOAT_RELEASES_APP_PRIVATE_KEY` remain repository-level secrets because v1 release workflows also read them.)

## Step-by-Step Release Commands

Always run from a clean checkout at the exact commit you are releasing (`git fetch origin && git checkout <sha>`).

### 0. Full CI before a release

`goat2` lands changes through the 3-stage Batch/Train merge flow (`AGENTS.md` "Landing and review"): Stage 1 individual feature PRs pass Fast CI and wait (direct-merge exceptions: docs-only PRs, urgent hotfixes, CI repairs), Stage 2 coordinator Batch/Train PRs run changed-area tests under the single `ci:train` label before integrating into `goat2`, and Stage 3 runs one official `lane=full` right before cutting a release.

A PR merge to `goat2` runs no CI job (force pushes and direct pushes/branch merges run the fast subset; each PR already passed the fast CI checks on its exact head: Repo Hygiene, `Fast TypeScript checks`: `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm lint:oxlint` with the `@goat2/oxlint-plugin` tests, the `@goat2/client` suite and the web core parity gate, `Fast Rust check`: `cargo fmt --check` and `cargo check --workspace --all-targets --locked`). Before a release (nightly, dry run or stable), dispatch the full suite on the candidate SHA and wait for it to be green:

```bash
scripts/ci-full.sh <40-char-sha>        # pushes ci/full-<sha12> at that commit, then dispatches ci.yml lane=full there
gh run list -R goat-si/goat --workflow ci.yml --branch ci/full-<sha12> --event workflow_dispatch -L 1
gh run watch <run-id> -R goat-si/goat --exit-status
git push origin --delete ci/full-<sha12>    # once the run has finished
```

The script does exactly this (a dispatch runs a ref's head, never a bare SHA, and `goat2`'s head moves every few minutes):

```bash
git push origin <sha>:refs/heads/ci/full-<sha12>
gh workflow run ci.yml -R goat-si/goat --ref ci/full-<sha12> -f lane=full
```

A dispatched run is a concurrency group of its own (keyed on its run id), so a later push to `goat2` never cancels it. Narrower lanes (`--lane rust|web`) check one area on demand; they never satisfy the release gate. Then validate the gates with step 1.

### 1. Validate Gates Without Tagging (`--check-only`)

```bash
node scripts/goat2-release.ts --sha <40-char-sha> --channel nightly --check-only
```

### 2. Run a Full End-to-End Dry Run (Builds, Signs, Notarizes, Verifies; Never Publishes)

```bash
# Preview the dry-run tag plan without mutating git:
node scripts/goat2-release.ts --sha <40-char-sha> --channel nightly --dry-run

# Create and push goat2-dryrun-v... to exercise the full pipeline without publishing:
node scripts/goat2-release.ts --sha <40-char-sha> --channel nightly --dry-run --push
```

### 3. Cut and Publish a Nightly Release

```bash
# Preview the auto-computed next nightly version (<newest Stable + one patch>-nightly.<YYYYMMDD>.<N>):
node scripts/goat2-release.ts --sha <40-char-sha> --channel nightly

# Create the annotated tag and push it to origin:
node scripts/goat2-release.ts --sha <40-char-sha> --channel nightly --push
```

### 4. Promote a Published Nightly to Stable

Recommended: promote a specific published nightly tag by name (`promote <nightly-tag> to stable`). This looks up the published non-draft prerelease on `goat-si/goat2-releases`, verifies its signed checksums and manifest, takes the full `<sha>` from that manifest, enforces all ancestry, CI, local, `GOAT2_STABLE_HOLD`, and `release-blocker` gates, and creates an annotated `goat2-v<X.Y.Z>` tag carrying the `Promoted-From: <nightly-tag>` trailer:

```bash
# Preview promotion plan without creating or pushing a tag:
node scripts/goat2-release.ts promote <nightly-tag> to stable

# Run a dry-run stable build & verification through GitHub Actions (never publishes):
node scripts/goat2-release.ts promote <nightly-tag> to stable --dry-run --push

# Create and push the stable tag (rebuilds all 5 targets for --channel stable from the exact commit):
node scripts/goat2-release.ts promote <nightly-tag> to stable --push
```

If the nightly is younger than 24 hours, the run started by the tag push stops at the soak gate. For an urgent fix, dispatch the same tag with the reason:

```bash
gh workflow run goat2-release.yml -R goat-si/goat --ref goat2-v<X.Y.Z> \
  -f channel=stable -f version=<X.Y.Z> -f nightly_tag=<nightly-tag> \
  -f publish=true -f hotfix_override="<incident and reason>"
```

Shorthand forms `promote <nightly-tag> --to stable` and `promote <nightly-tag>` (defaults to `stable`) are also supported, as is `--sha <40-char-sha> --channel stable [--push]`.

### 5. Provisioning Ed25519 Desktop & Host Release Signing Keys (Required for Production)

Generate an Ed25519 keypair offline (never commit private keys or print them into logs):

```bash
openssl genpkey -algorithm ED25519 -out goat2-updater-private.pem
openssl pkey -in goat2-updater-private.pem -pubout -out goat2-updater-public.pem
```

1. Store the contents of `goat2-updater-private.pem` in `GOAT2_RELEASE_ED25519_PRIVATE_KEY` (either as a repository secret or scoped to the `goat2-release-assemble` environment: `gh secret set GOAT2_RELEASE_ED25519_PRIVATE_KEY --repo goat-si/goat --env goat2-release-assemble < goat2-updater-private.pem`).
2. Provision the matching public key (`goat2-updater-public.pem`) either via the `goat-si/goat` repository variable `GOAT2_RELEASE_PUBLIC_KEY` (`gh variable set GOAT2_RELEASE_PUBLIC_KEY --repo goat-si/goat < goat2-updater-public.pem`) or by committing it to `apps/desktop/resources/release-public-key.pem`. On every production release (`dry_run == 'false'`), `desktop_mac` and `desktop_other` fail early if no public key is provisioned, bundle and verify it via `--expect-public-key-file`, `assemble` runs with `--require-feed-signature` to produce signed desktop feeds and `SHA256SUMS.sig` (verified by `crates/goat2-host-service/src/update.rs`), and `publish-release.ts` requires and uploads `SHA256SUMS.sig`.
3. Securely archive a backup in the team password manager and delete the local `goat2-updater-private.pem` file once stored.

### 6. Turning On the ML-DSA-65 Host Update Signature (Required Before the First Stable)

This is on. The key has been committed and both channels have published `SHA256SUMS.mldsa65.sig` since `goat2-v0.1.0-nightly.20261226.4`; every Stable release has it. Steps 1 to 3 below record how it was turned on.

Host updates (`goat2-host update`, `crates/goat2-host-service/src/update/pq.rs`) trust one ML-DSA-65 key compiled into the binary. A key on the command line or in `GOAT2_RELEASE_MLDSA65_PUBLIC_KEY_PATH` is honoured only by local builds. Ed25519 must always pass; a published ML-DSA-65 signature must pass too, under either policy. What a missing one means is the host's policy:

| Policy | Who | ML-DSA-65 signature missing | No key compiled in |
|---|---|---|---|
| `prefer` (phase 1) | nightly and local builds by default | Ed25519 alone accepted | Ed25519 alone accepted |
| `require` (phase 2) | stable always; others with `GOAT2_RELEASE_MLDSA65_POLICY=require` or `goat2-host update --mldsa65-policy require` | refused | every update refused |

Stable builds refuse a request for `prefer`. "Missing" means HTTP 404 for `SHA256SUMS.mldsa65.sig` (or no file beside `--archive`); any other download or file error is refused under both policies. The automatic server update passes the host's policy to its updater on the command line. Signed manifest updates (`goat2-host update --manifest ... --candidate ... --target ...`) carry Ed25519 only, so stable builds and hosts set to `require` refuse them. The release workflow refuses to start a production stable release (`prepare`) or assemble one from a commit without the key. Desktop app updates (electron-updater feeds) stay Ed25519-only in this phase.

1. Generate the keypair offline: `node scripts/release/mldsa65-keygen.ts --private-key-out ~/goat2-mldsa65-private.pem --public-key-out crates/goat2-host-service/src/update/release-mldsa65-public-key.pem` (Node 26; it writes the private key with mode 0600 outside the repository, refuses to overwrite either file, self-checks the pair with the release context and prints neither key). OpenSSL 3.5 works too (`openssl genpkey -algorithm ML-DSA-65 -out goat2-mldsa65-private.pem` then `openssl pkey -in goat2-mldsa65-private.pem -pubout -out release-mldsa65-public-key.pem`). Never commit or print the private key.
2. Store the private key: `gh secret set GOAT2_RELEASE_MLDSA65_PRIVATE_KEY --repo goat-si/goat --env goat2-release-assemble < goat2-mldsa65-private.pem`. Nothing changes yet; the workflow ignores it while no public key is committed.
3. In one pull request, commit the public key as `crates/goat2-host-service/src/update/release-mldsa65-public-key.pem` and set `EMBEDDED_RELEASE_MLDSA65_PUBLIC_KEY_PEM` in `pq.rs` to `Some(include_str!("release-mldsa65-public-key.pem"))`. `cargo test -p goat2-host-service` fails if the two disagree.
4. From that commit on, `assemble` refuses to run without the matching secret, signs `SHA256SUMS` with both keys and checks the ML-DSA-65 signature the way hosts do, and `publish-release.ts` uploads it and refuses any later release of the channel that lacks it. Right before publishing, the `publish` job runs `scripts/release/mldsa65-publish-guard.ts` from the workflow's own commit (`github.workflow_sha`), whatever commit the release was built from: when that commit has the key, the release must be signed with it and the newest published release of the channel must verify under the same key, and a channel that shipped the signature cannot publish without one. Hosts running a release built from that commit refuse updates that lack a valid ML-DSA-65 signature.
5. Keep it on. Removing the key file or the secret strands stable hosts and hosts set to `require`: they refuse Ed25519-only releases, and the workflow refuses to publish them. Rotating the ML-DSA-65 key needs a release signed by the old key that embeds the new one; the assembler does not support that yet (tracked as follow-up R4-PQ-2), so plan a rotation with the release owners first. The key inventory and the phase 2 cutover checklist are in [OD-3](design/pq-key-inventory-od3.md).
