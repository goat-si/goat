# Release

Authority: `docs/RELEASE.md`. A Nightly is cut from one fixed SHA; other work keeps landing meanwhile.

1. Pick a SHA on `origin/goat2`.
2. Full CI on that exact SHA (`scripts/ci-full.sh <sha>`); all required jobs green. A known flake may be rerun once
   with `gh run rerun --failed`; any other red stops the release.
3. Check the Linux glibc floor: `rg -n 'libc::(gettid|tgkill|close_range|pidfd_open)\b' crates` must find no call
   (use `libc::syscall`; a comment that names one is fine).
4. The `web-flat-check` gate (`node apps/web/scripts/check-web-flat.mjs`) passes.
5. On a clean worktree at the SHA: `node scripts/goat2-release.ts --sha <sha> --channel nightly --check-only`.
6. Tag: `node scripts/goat2-release.ts --sha <sha> --channel nightly --push` (release owners only).
7. Watch `goat2-release.yml` through its build jobs, `verify_linux_old_distro`, `assemble`, `publish` and
   `mirror_public`; then check the release, both update feeds and the Linux ABI verifier result.
8. Every installed bundle (desktop app per OS, server archive, installers) carries `goat2-pen-rust` and its copy
   `goat2-pen` next to `goat2-host`.
9. Native mobile builds come from the released SHA (`apps/mobile-ios`, `apps/mobile-android`).
