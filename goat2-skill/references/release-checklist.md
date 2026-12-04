# Release checklist

Authority (goat2 repo): docs/RELEASE.md (goat2 repo `docs/RELEASE.md`) . This list puts the steps in order
and says where each runs. A Nightly is cut from one fixed SHA; other lanes keep landing while it is cut and nothing
waits for the release.

1. Pick the SHA on `origin/goat2`.
2. **Full CI on that exact SHA** (any host with `gh`): `scripts/ci-full.sh <40-char-sha>`, wait for the run to be
   green on all six required jobs (RELEASE.md "Required Release Gates"), then delete the `ci/full-<sha12>` branch.
   A known flake may be rerun once with `gh run rerun --failed`; any other red stops the release.
3. **glibc 2.28 floor** (any host): no direct call to a glibc symbol newer than 2.28 in Rust code.
   ```sh
   rg -n 'libc::(gettid|tgkill|close_range|pidfd_open|pidfd_send_signal|pidfd_getfd)\b' crates
   ```
   Each hit must become `libc::syscall(libc::SYS_<name>, ...)` (the `gettid` in `goat2-host-search` backfill was fixed
   in `86d29a65a7`). std's own weak references are fine; in `nm` output a strong `U` reference is the problem.
   The ABI verifier (`scripts/release/verify-abi-floor.ts`, run by `goat2-release.yml` "Verify platform desktop and
   server release") fails the release on any such symbol. The `Linux release artifacts` job in `ci.yml` catches it
   earlier; it was not on `goat2` at `cd129e0b25`.
4. **v1-lift hashes**: an edit to a lifted GOAT 1 file updates its hash in `scripts/v1-lift.d/*.txt` and its
   `docs/PROVENANCE.md` row in the same branch (Repo Hygiene runs `v1-lift.py --check`).
5. **Local gates on lidge**, in a clean GOAT worktree at the exact SHA:
   `node scripts/goat2-release.ts --sha <sha> --channel nightly --check-only`. It runs
   `cargo test --locked -p goat2-parity`, `pnpm -r typecheck`, `pnpm check:ratchets` and
   `python3 scripts/v1-lift.py --check`.
6. Optional dry run (RELEASE.md step 2).
7. **Tag from the owner's Mac**: `node scripts/goat2-release.ts --sha <sha> --channel nightly --push` (stable: RELEASE.md
   step 4). Only the owner or a person they name pushes the tag.
8. Watch `goat2-release.yml` until the verify jobs ("Verify Linux ... on Ubuntu 22.04", "Assemble and verify bundle")
   pass. Then check the published release, both update feeds and the Linux ABI verifier result.
9. **pen2 in every bundle**: the desktop app on each OS, the server archive and the installers carry `goat2-pen`; the
   host finds it next to its own binary before PATH. A release without pen2 is not published.
10. TestFlight builds come from the released SHA:
    mobile-testflight-goat2.md (goat2 repo `docs/operations/mobile-testflight-goat2.md`).
