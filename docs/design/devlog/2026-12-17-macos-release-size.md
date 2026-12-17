# macOS release size on Apple silicon

At `c4cd423907fc5979bfb01af3fe264875222c1eaf`, the arm64 app built a universal Computer Use helper. Selecting the existing arm64 build saves 65,159,168 bytes in a local ad-hoc build.

## Helper measurements

The macOS workflow requires arm64 at `.github/workflows/goat2-release.yml:573–579`. The call at `scripts/build-dev-app.sh:961` omitted the architecture. The existing builder at `scripts/build-computer-use-helper.sh:262–270,286–315,462–480` keys its cache by architecture, thins the two pinned executables before signing and compiles the matching Swift launcher. The standalone default stays universal. GOAT 1 also selected the artifact architecture at `scripts/desktop-artifact-computer-use.ts:315–329` on `bd37d35b333b`. No code was copied.

Observed regular file sizes in bytes from two isolated runs of `scripts/build-computer-use-helper.sh --ad-hoc --cua-driver <extracted-driver> --arch <arch>`. Both used the same archive verified against `crates/goat2-host-cua/src/cua/pin.rs:29–32`. The Dev signature and plist differ from a notarized Nightly.

| File | Universal | arm64 |
| --- | ---: | ---: |
| cua-driver | 118,026,608 | 57,176,432 |
| cua-cursor-theme | 5,461,824 | 2,578,240 |
| Swift launcher | 2,760,896 | 1,335,488 |
| Icon, notices, plist and signature resources | 184,666 | 184,666 |
| Entire helper | 126,433,994 | 61,274,826 |

Both passed `codesign --verify --strict --deep`, nested binary verification, `lipo -archs`, driver version `0.73.1-goat.15` and byte comparisons for both notices. The app script's `cu_helper_check` passed after stamping and sealing a scratch outer app for each build. No change to entitlements, team requirements, attestation or TCC identity.

## Host measurements and decision

The retained package commands below use the same source stamp `c4cd423907fc`, macOS deployment target 13.0 and default features. The host and CLI feed both the app and its macOS server archive. The local version is `0.0.0+c4cd423907fc`. These are arm64 measurements. The owner-reported Nightly sizes came from a different build.

At baseline, `size -m` reported 373,882,880 bytes of `__TEXT` including 296,016,072 bytes of code, 18,354,992 of exception tables, 31,254,812 of frame data, 4,805,096 of compact unwind info and 21,526,856 of constants. The remaining segments were 5,390,336 bytes of `__DATA_CONST`, 229,376 of `__DATA` and 5,390,336 of `__LINKEDIT` before re-signing. No DWARF. The release profile at `Cargo.toml:191–199` already strips symbols and uses ThinLTO.

A separate `cargo rustc --locked --release -p goat2-host --bin goat2-host -- -C link-arg=-Wl,-map,<map>` build took 1,027.26 s and had the same file size. Summing live linker-map entries by object within `__TEXT,__text` gives approximate post-LTO attribution. Core accounted for 49,747,004 bytes, WS 33,729,220, MCP dispatch 26,628,692, bot 20,821,292 and ORT 15,809,060. The largest functions included Swift's tree-sitter lexer (378,396 bytes), an ONNX Runtime type dispatcher (223,404) and several `CommandValue` deserializers (up to 195,836 each). The large data symbols included Swift and Kotlin parse tables (2,644,488 and 2,413,150 bytes). The 32 KiB frame dictionary is used at runtime. Source inspection found no embedded web distribution, font, Wasm or ONNX model to remove. Keep semantic search, parsers and unwinding enabled.

An opt-level-only package override reduced machine code but grew the file to 438,285,392 bytes with a 96,665,600-byte `__LINKEDIT`. A minimal Cargo 1.95 probe reproduced the symbol retention. Explicit package stripping restored the intended release policy. Both options belong only to the macOS packaging command at `scripts/build-dev-app.sh:854` on the base. No change to the shared release or mobile profiles, remapping, signing, debug artifact policies or Windows and Linux invocations.

## Reproduction and checks

Build with `cargo build --release --locked -p goat2-host -p goat2-acp-mcp-bridge -p goat2-screen-cell`. Repeat with `--config 'profile.release.package.goat2-host.opt-level="s"' --config 'profile.release.package.goat2-host.strip="symbols"'`. The Rust outputs were 384,870,384 → 348,028,448 bytes for the host and 31,386,048 → 30,539,312 for the CLI. The bridge and screen cell were byte-identical. The new host has 255,456,264 bytes of machine code and still has all three unwind and exception sections. No dSYM bundles appeared.

The table counts regular file bytes after local ad-hoc hardened signing (`codesign --force --options runtime -s -` for the Rust binaries).

| Component | Baseline | Updated | Saved |
| --- | ---: | ---: | ---: |
| goat2-host | 382,650,880 | 346,023,152 | 36,627,728 |
| goat2 | 31,221,664 | 30,379,856 | 841,808 |
| Computer Use | 126,433,994 | 61,274,826 | 65,159,168 |
| Total | 540,306,538 | 437,677,834 | 102,628,704 |

With warm dependencies the original packaging command took 1,321.12 s including time queued behind the map build. The interval between build completions was 668.34 s. The updated command took 225.57 s. CPU user times were 3,809.88 and 2,639.70 s. Host load and cache state differed. After `cargo clean --release -p goat2-host` for each run, warm kache restores took 3.24 and 4.87 s (+1.63 s), reproducing both binaries byte for byte. Helper builds took 140.50 and 26.38 s with a shared Swift module cache. These are local observations. Windows cross-build commands and their 110-minute timeout are unchanged.

- Signed host startup with a fake engine and isolated data reached operational status in both builds. Seven alternating warm trials per build gave median startup 188.08 → 186.06 ms and 78.52 → 80.33 µs per loopback `/health` request (500 per trial). This smoke test covers neither inference nor production workloads. CLI help was identical and both version checks passed.
- `cargo test --locked -p goat2-host -p goat2-host-cua --lib` passed 109 and 981 tests, with seven ignored. The first run put temp files under home, invalidating two outside-home symlink tests. The standard temporary directory restored their intended setup. The ignored `cua::driver::tests::the_helper_runs_the_driver_under_its_own_responsibility` also passed separately with the new arm64 helper.
- Both new regression tests failed on the old arguments and passed on the new ones. Swift checks and private SPI audit, driver fetch, signing identity, release ABI checks, package, compile cache, signing and SignPath workflow tests passed (40 Node tests, one external-fixture skip). The Mach-O floor checker reported 13.0 on the actual executables.
- `cargo fmt --check`, `cargo clippy --locked -p goat2-host -p goat2-host-cua --all-targets -- -D warnings`, `pnpm typecheck`, `pnpm check:ratchets` and both layer checks passed. The release build retained the baseline unused re-export warning at `crates/goat2-host/src/mcp.rs:26`.
- `scripts/test-dev-app-signing-preflight.sh` failed identically on base and branch after the shared build lock cleared. One fixture compares a noncanonical key path and four expect the previous Electron RunAsNode policy. No change to these checks or to the fuse policy.
- NOT RUN: Developer ID signing, notarization, interactive TCC grants, cross-platform builds and release CI. Local signatures cover the signing sequence and seals only.
