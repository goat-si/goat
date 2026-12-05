# P1 release packaging

Baseline verified on origin/goat2 at `91612e6346170d8d1dd1d94ff215e74bd830262f` on 2026-12-05. Landing and READY require the coordinator's morning Nightly tag clearance.

| Slice | Current release behavior | Work |
| --- | --- | --- |
| s1 — Cursor on Windows ARM64 | The pinned Cursor SDK 1.2.0 omits a Windows ARM64 native package. The helper reports the unsupported target before loading the SDK. The SDK parity and helper probe/initialize tests pass. | Close the landed backlog entry from `7f3a56c2426`. |
| s2 — Electron fuses | The packager flips and reads back the Linux and Windows fuse policy. The normal workflow passes the NSIS install directory into verification. A Windows desktop verifier call without that directory can omit both readback and the ASAR integrity check. | Require installed-payload evidence on Windows desktop verification. Preserve host-only verification and the dependency-free assembly import from `4cf713576e6`. |
| s3 — Linux Desktop | The launcher from `211585261615` handles restricted kernels. The release publishes a tarball, and the updater hands it to shell.openPath. Opening an archive does not upgrade an installation. | Add an installable package, verify the distributed contents and wire the signed desktop feed to a package-manager update. Preserve a portable distribution for existing users. |

Baseline command (16 passed, zero failures or skips):

```sh
node --test apps/engine-helper/test/cursor-platform.test.ts scripts/release/{assemble-import,desktop-fuses,linux-desktop-wrapper}.test.ts
```

GOAT 1 pins the same SDK in `packages/provider-cursor/package.json:52`. Its builder emits AppImage and Debian packages in `scripts/build-desktop-artifact.ts:3098`. The release verifier lists both architectures in `scripts/lib/release-verify.ts:506` and defines the version-free AppImage name used for in-place updates at line 513.

**Owner item.** Windows Authenticode signing requires the owner's certificate.

The s1 SDK check passed all three tests. The independent review of s1 and s2 (`d49e10571d9c`) found no P0/P1 issues. The Windows workflow installs the exact NSIS artifact immediately before passing the installation directory to verification. A standalone caller remains responsible for supplying the corresponding installation. The existing host-only report cannot satisfy assembly’s desktop inventory.

## Prepared branches — waiting for morning Nightly clearance

| Branch | Changes and evidence |
| --- | --- |
| `goat2_p1_release_packaging_s1` | Cursor backlog closure and this lane record. All three SDK tests pass. The guard remains at `apps/engine-helper/src/engines/cursor/index.ts:67`. |
| `goat2_p1_release_packaging_s2` at `d49e10571d9c` | Windows desktop verification rejects a missing staged installation. The host-only report still passes. The new negative test failed against the baseline. Release CLI and release-script tests passed 85 with one optional artifact smoke skipped. |
| `goat2_p1_release_packaging_s3` at `03713a7453` | Adds Debian x64/arm64 packages alongside portable tarballs. The signed desktop feed selects the Debian package. The installed helper authenticates the staged package, checks its channel, architecture and version, and asks apt to upgrade. The release workflow installs the package in its Ubuntu 22.04 container. |

Independent review of the s3 production changes at `115ade9825` reported zero P0/P1 findings. The final commit documents portable migration and package-manager recovery and removes two trailing blank lines in tests. GOAT 1 also ships an AppImage; this slice uses the existing tarball for portable installs and a Debian package for package-managed updates.

At the s3 code head, the release and desktop updater suites passed 214 tests and skipped the optional published-binary smoke. Six privileged-helper tests passed. The isolated real apt/dpkg upgrade installed a signed 2.0 over 1.0 and kept 2.0 after each refusal (wrong signature, equal version, lower version and unsatisfied dependency). The package-to-verifier test builds real tar and Debian archives using fixture binaries. Workspace typecheck, focused strict release-script typecheck and ratchets passed.

```sh
node --test scripts/goat2-release.test.ts scripts/release/*.test.ts apps/desktop/src/updates/*.test.ts
python3 -B -m unittest discover -s scripts/release -p test_linux_install_update.py
pnpm -r typecheck
pnpm check:ratchets
```

NOT RUN: live polkit GUI authorization, Windows installer execution, the Ubuntu 22.04 release workflow, a production release, or full CI. The coordinator owns the Nightly timing decision. The three branches are pushed. Landing and the final worktree sweep are pending.
