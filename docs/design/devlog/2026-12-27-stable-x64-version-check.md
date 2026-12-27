# Stable v0.1.0: the x64 version check refused a correct host

**Status:** fixed on `goat2_release_host_version_check`. Product code is unchanged.

Stable run 52090327465 built `9089167fca00`. macOS arm64 and Linux arm64 passed. Linux x64 failed while packaging:
`goat2-host does not contain the build stamp goat2-v0.1.0: it was built with other inputs`.

## Cause

The packager looked for the release tag as one piece of text inside the binary. On x64, rustc 1.95 writes the 12 bytes of
`goat2-v0.1.0` into two instructions (8 and 4 bytes), and the linker drops the unused text. Shown on lidge with a
small program that has the form of `version.rs`: it prints the right version and the text is not found, at opt-level s
and 3. The longer Nightly tag stays in one piece, and so does the short one on arm64. The compiler writes the same two
instructions for x86_64-pc-windows-msvc. The failed host itself was not run: the author has no read access to the runner's files.

## Fix

- `write-build-info.ts`: a binary built for this machine is run and must answer the expected version. Only a foreign
  binary is searched. Checked on lidge with a real x64 program whose stamp is split: right version accepted, wrong refused.
- `goat2-release.yml`: a dispatch that builds an older commit takes this one check from the dispatched workflow's commit.
- `goat2-release.yml`: with `GOAT2_WINDOWS_HOSTED_XBUILD` `off`, Windows legs in the release run compile natively, as
  they do in `goat2-windows-release.yml`.

## Limit

A signed release builds Windows in a run that must start on the release commit, so it uses that commit's own check. To
release `9089167fca00` with this fix, `GOAT2_SIGNPATH_ENABLED` has to be off for that run.

## Result

Run 52097809198 built and published `9089167fca00` with this check on 2026-12-27. Linux x64 and Windows x64 passed the
packaging step. The first publish attempt then failed after the release was public: `feeds/host-latest.json` was read
back within two seconds of being written, and GitHub most likely still answered with the old content. A rerun of the job
completed it. `publish-release.ts` now reads again for up to 30 s before it gives up.

NOT RUN: a real publish with the longer read-back.
