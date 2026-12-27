# Server archives without a Node runtime

Lane goat2_remove_server_node, 2026-12-27, for v0.1.0. Base `4bd4fa0f998`.

## Outcome
No GOAT 2 server archive carries Node.js any more. On macOS arm64 that is 146 MB less on disk per installed version.
Hosts that are already installed can still update, because a small program now sits where Node was.

## What we found
- Nothing in the product started the bundled Node. `goat2_engine_api::process::bundled_node` had only test callers. The
  searches covered paths built by hand, PATH entries, provider installs, npx and MCP servers, the Linux and Windows
  desktop packages, and the install and service scripts. Those use the person's own Node or none.
- The only users were checks. Updaters and both installers up to `goat2-v0.1.0-nightly.20261226.4` require
  `node/bin/node` (`node/node.exe` on Windows) and `node/LICENSE` as regular files, run `--version` and need exit code 0.
  They do not compare the version.
- The macOS updater of 20261204.1 did not require Node yet. Its Linux updater did.

## Decisions
- The stand-in is a copy of the archive's own `goat2-screen-cell`. It is a native program on all five targets, about
  2 MB, prints a version with exit code 0, and is already built and signed. It is copied while packaging, after signing,
  so it keeps the signature. A shell script would have no code signature on macOS and cannot be a Windows `.exe`.
- `node/LICENSE` is a short text that says what the program is.
- New updaters and installers neither require nor run it. The release verifier requires it, compares it byte for byte
  with `goat2-screen-cell` and runs it with `--version`. A full Node runtime therefore fails the release.
- It can go once no supported host predates v0.1.0 (`legacyNodeEntries` in `scripts/release/server-archive-layout.ts`).
- `fetch-server-runtime.ts` no longer downloads Node. hc, conpty and ONNX Runtime are unchanged.
- No workflow file changed. `goat2-release.yml` still passes `--server-runtime-dir` to the macOS packager, which accepts
  and ignores it, and two workflow comments still mention the pinned Node.

## Proof
Archives are the published `.4` ones repacked, once with the stand-in and once with no `node/` folder. All runs used
scratch homes, data folders and prefixes.

| Installed release | How | With the stand-in | No Node entry |
|---|---|---|---|
| 20261226.4, macOS arm64 | staging code from source | accepted | refused, `archive lacks node/bin/node` |
| 20261226.4, Linux x64 | staging code from source | accepted | refused, same message |
| 20261210.3, macOS arm64 | staging code from source | accepted | refused, same message |
| 20261204.1, Linux x64 | the published host, `goat2 update apply --stage-only` | accepted | refused, same message |

The published `.4` and 20261210.3 hosts trust only the built-in release keys, so a repacked archive cannot reach their
staging step. Their source was used, with a temporary test that calls `stage_archive`. 20261204.1 accepts a throwaway
key through its own option.

The shell installers ran with `--no-service` on macOS arm64 and Linux x64, on the archive the packaging function wrote.
The runs passed the archive's SHA-256, so they did not cover the signed download path.

| Installer | With the stand-in | No Node entry |
|---|---|---|
| 20261204.1 | installed on both | refused on Linux, installed on macOS (it did not require Node there) |
| 20261210.3 | installed on both | refused on both |
| 20261226.4 | installed on both | refused on both |
| this change | installed on both | installed on both |

For Windows the `.4` installer's rule was read in the script: the same two files, then `node\node.exe --version` with exit
code 0.

The release verifier's `checkServerPieces` ran on the real `.4` files of all five targets. It passes the new layout and
refuses both the full Node and the missing entry. On macOS the stand-in passes `codesign --verify --strict` with
hardened runtime and team `U9ATA49N28`.

## Size
Each row repacks the published `.4` archive the same way before and after.

| Target | Packed | Unpacked |
|---|---|---|
| macOS arm64 | 234.9 MB to 191.9 MB | 651.6 MB to 507.2 MB |
| Linux x64 | 311.1 MB to 262.5 MB | 851.3 MB to 703.3 MB |

The Node file itself was 150.3 MB on Linux arm64, 105.3 MB on Windows x64 and 91.4 MB on Windows arm64. The stand-in is
2.2 MB, 2.7 MB and 2.4 MB there.

## Checks
- `node --test` over `scripts/release/*.test.ts`, the third-party notice tests, `scripts/verify-electron-fuses.test.ts` and
  `apps/desktop/scripts/standalone-node-security.test.ts`: 466 passed, 0 failed, 13 skipped.
- `scripts/test-install-goat2-server.sh`: passed on macOS and Linux. It skips the systemd linger case on both and the
  real `flock` case on macOS.
- `cargo test -p goat2-host-service --lib -- update::`: 184 passed on Linux x64, 180 passed on macOS arm64 in the last run.
- `cargo test -p goat2-engine-api --lib working_folder_tests`: 2 passed.
- `cargo clippy -p goat2-engine-api -p goat2-host-service --all-targets -- -D warnings`, `cargo fmt --check`,
  `pnpm check:ratchets` and `node scripts/check-discipline.ts origin/goat2 HEAD`: exit code 0.
- An independent review took two rounds and ended with no P0 or P1 caused by this change.

On macOS `update_run_applies_a_delta_and_rotates_the_base` fails now and then with "another update is running". It is not
new. The binary built from the unchanged base failed it in 2 of 6 single runs and in 2 of 3 suite runs. The changed code
passed 6 of 6 single runs and failed it in both of its first suite runs.

## Known limits
- Downgrading to an archive older than the native speech engine, such as 20261210.3, is refused for its missing
  `speech-engine` files. That rule is older than this change. An archive with a full Node, such as `.4`, still installs.

## Not run
- NOT RUN: any Windows run of the stand-in, the old updater, or either `install-goat2-server.ps1` (no Windows or
  PowerShell here). The PE type and architecture of the stand-in were checked for x64 and arm64 with the verifier.
- NOT RUN: Authenticode on a signed Windows stand-in. The published `.4` Windows files are unsigned. The copy is made
  after signing, so it has the same bytes as the signed `goat2-screen-cell.exe`.
- NOT RUN: Linux arm64 execution. Its files were checked, not started.
- NOT RUN: notarization of an archive in the new layout. The next release run does that.
