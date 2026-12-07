# Release: cross-build the win-x64 and linux-arm64 host binaries on lidge

## Goal

Shorten the release critical path. The Rust host build of the Windows x64 and Linux arm64 desktop legs moves
to the self-hosted lidge runner as a cross-build; packaging, verification, the NSIS install smoke and the
Ubuntu 22.04 check stay on the real platform runners. With `LIDGE_RUNNERS` off, the native build stays as it was.

## Baseline & Audit Evidence

- Observed, release run 47716032240 (Nightly `goat2-v0.1.0-nightly.20261207.2`, `64bcc31c46e6`): Windows x64 54 min
  (step "Build Rust host binaries" 2737 s on `windows-2025`), Windows arm64 46 min, Linux arm64 26 min (1332 s on
  `ubuntu-24.04-arm`), macOS 17 min, Linux x64 7 min on lidge.
- Reported by the coordinator, probe workflow on `probe/win-linux-xbuild` (runs 47755074242, 47757053355): cargo-xwin
  0.24.2 builds the Windows x64 binaries on lidge in about 8 min; `cargo zigbuild` builds Linux arm64 in about 8 min.
- Observed: the native Windows x64 exes of that Nightly import no `vcruntime*`, `msvcp*`, `ucrtbase` or
  `api-ms-win-crt-*` DLL (static CRT from `scripts/release/rust-path-remap.sh`) and carry only remapped `/cargo` and
  `/rustc/<hash>` source paths.
- Read in cargo-xwin v0.24.2 `src/compiler/clang_cl.rs`: user `CFLAGS`/`CXXFLAGS` are appended to `CFLAGS_<target>`,
  and the static CRT and `libucrt` are linked only when `RUSTFLAGS` contains `+crt-static`. `rust-path-remap.sh` adds
  that flag only on a Windows host, so the cross-build adds it. lidge has no `lld-link`; cargo-xwin links with the
  toolchain's `rust-lld`.
- Read: `crates/goat2-host/build.rs` embeds `windows.manifest` (`/MANIFEST:EMBED`, #4136), which landed after the last
  Nightly; the cross-build checks that the linker kept it.
- Read: GOAT 1 `goat-nightly.yml` installs Spectre-mitigated MSVC libraries; nothing in GOAT 2 builds with
  `/Qspectre`, so the cross-build does not need them.

## Decisions

- No job-level `needs` from `desktop_other` on `host_xbuild`: a matrix `needs` would hold every leg, and Windows
  arm64 (46 min, still native) would become the new critical path. The two prebuilt legs prepare everything else and
  then poll this run's jobs API, bounded at 60 min, for their own cross-build before packaging.
- All new logic is inline in `.github/workflows/goat2-release.yml`: a dispatched dry run checks out the built
  `goat2` SHA, so a new script on the branch would not run.
- `goat2-release-cache.yml` keeps the win-x64 and linux-arm64 warm-ups because the `LIDGE_RUNNERS=off` native fallback
  still restores those caches.
- `host_xbuild` is a matrix with an `xwin_args` slot so the Windows arm64 lane can add its target as one entry.

## Verification

Dry runs are `workflow_dispatch` from the branch with `publish=false`. `desktop_mac` and `assemble` fail at once
on their tag-only environments; `publish` cannot run (dry run, environment and input gates).

- Review round 1 (gpt-6.1-terra xhigh): P1 the build-path check aborted on a clean binary under `pipefail` (grep exit
  1), fixed; P2 the wait could outlast the 120-min job, cut to 60 min.
- Found by dry run 47763715876: cc-rs 1.2 combines `CFLAGS` with `HOST_CFLAGS`, so `/clang:` maps in the global
  `CFLAGS` broke ring's host compile. The global flags stay GCC-style; the clang-cl maps go through `CL_FLAGS`.
- Read: the official Rust 1.95 `rust-lld` has no libxml2, so lld merges `/MANIFESTINPUT` through an external `mt.exe`;
  the job links the runner's `llvm-mt` as `mt.exe`.
- Observed, dry run 47765350300 (`48779df28aa3`, lidge shared with a full CI run): both cross-builds and their checks
  green; the Windows x64 exes import exactly the native DLL set (no CRT DLL) and no binary carries an absolute lidge
  path. Desktop windows x64 green: NSIS install, 85 verification checks, the installed `goat2-host.exe` printed the
  dry-run tag, helpers loaded, uninstall. Desktop linux arm64 green, Verify Linux arm64 and x64 on Ubuntu 22.04 green.
  Leg times: Windows x64 32 min (cross-build queued 10 min behind full CI), Linux arm64 27 min.
- Observed, dry run 47769345283 (`b91c2ecc8a4d`, includes #4136): the Windows x64 cross-build embeds the
  `goat2-host` manifest ("embedded application manifest present"), with the same imports.
  Leg times with lidge otherwise idle: Windows x64 20.8 min (54 before), Linux arm64 18.5 min (26 before); the
  cross-builds took 13m18s (Windows x64) and about 13 min (Linux arm64) of cargo while sharing lidge with each other and
  the Linux x64 leg. That left the native Windows arm64 leg (42 min in this run) as the critical path; #4170 moved
  its Rust build into `host_xbuild` as well.
- Landed: squash `b4640172b98` (#4161), identical to the reviewed head for the workflow, `docs/RELEASE.md` and this
  entry. Review: gpt-6.1-terra xhigh, round 2 APPROVE (P2 fix-forward: the 60-min wait starts after preparation, so
  it does not reserve packaging time against the job start; measured preparation 4 min and packaging 5 min).
- Observed, PR #4161: `Fast Rust check` fails because cargo cannot fetch the git dependency `lidge-jun/agent-iphone`
  (private; `goat2-phone` from `271364186cf`), the same failure as the `goat2` pushes since 07:08 UTC. It is independent
  of this change and will also stop Rust builds of any later `goat2` SHA in CI and releases until that dependency is
  reachable.
- NOT RUN: a dry run of the `LIDGE_RUNNERS=off` path after this change (its steps are the unchanged native ones,
  re-enabled by `HOST_PREBUILT=false`); a tag-triggered dry run (tags are not pushed from this lane).
