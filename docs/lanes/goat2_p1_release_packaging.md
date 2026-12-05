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
