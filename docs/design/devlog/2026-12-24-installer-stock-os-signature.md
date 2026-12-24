# Installer signature check on stock macOS and older Linux

## Goal

`scripts/install-goat2-server.sh` and `pen/install/install.sh` verify the Ed25519 signature of `SHA256SUMS` on a machine
that has only its system tools (macOS with `PATH=/usr/bin:/bin:/usr/sbin:/sbin`; Linux without OpenSSL 3), before they
download the archive. The signature stays mandatory: no path installs a download on a checksum alone.

## Baseline & Audit Evidence

Baseline `b27963d2f44` (2026-12-24). Work class C4 (security, release).

- Observed: with the restricted PATH on macOS 27 (LibreSSL 3.3.6, Python 3.9.6 without `cryptography`, Perl 5.34.1), the
  live Nightly install downloads the 224 MB archive and then exits 1 with `SHA256SUMS verification requires OpenSSL 3 or
  Python cryptography and a valid signature`.
- Observed: `scripts/install-goat2-server.sh:78-97` and `pen/install/install.sh:94-136` know only OpenSSL 3 and Python
  `cryptography`. Every download path of the server installer (lines 264, 274, 293, 319, 339) fetches the archive before
  `fetch_sums`. `pen/install/install.sh` already verifies first.
- Observed: no workflow runs `scripts/test-install-goat2-server.sh`, `scripts/release/pen-install-trust.test.ts` or
  `pen/scripts/installcheck.sh`.
- Observed: `feeds/host-latest.json` and `releases/latest/download/latest` answer 404, so the Windows command in
  `docs/RELEASE.md:128` cannot work until a Stable release exists.
- Inferred: `/usr/bin/python3` is a stub on a Mac without the Command Line Tools. `command -v python3` finds it, so the
  release feed parser fails there before any signature check. `/usr/bin/jq` exists only from macOS 15, and GOAT 2 supports
  macOS 13.5 (`scripts/build-dev-app.sh:1054`).

## Plan

1. **Verifier order**: OpenSSL 3+, then Python `cryptography`, then a built-in Perl program. A refusal is final. A Python
   that is missing, crashes or exits 0 without the word `verified` did not check anything, so Perl has to. With no verifier
   the installer stops.
2. **Built-in verifier** (RFC 8032 section 5.1.7, pure Ed25519), the same text in both installers:
   - Perl 5 with 64-bit integers and only `strict`, so Debian's `perl-base` is enough. SHA-512 comes from `sha512sum` or
     `shasum -a 512`, the tools the installer already uses for SHA-256.
   - Field elements are 15 limbs of 17 bits. Two carry passes leave limb 0 at most 131090 and the others at most 131071, so
     every sum of products stays under 2^43; 2p is added before a subtraction. One complete addition formula serves
     addition and doubling.
   - A failed or empty hash would make k = 0, which anyone can sign for. The hash command must exit 0 with exactly 128 hex
     digits over an input of the expected length.
   - Refuses: base64 that is not the canonical 88 characters, S >= L, a public key that is not a canonical curve point,
     and any R whose bytes differ from the canonical encoding of [S]B - [k]A (this covers a non-canonical or off-curve R).
   - The key comes from the pinned PEM only. Success needs exit 0 and the word `verified` on stdout, so an empty or
     truncated program is a refusal. `PERL5OPT`, `PERL5LIB`, `PERL_UNICODE` and `PERLIO` are neutralized.
3. **Verify before download**: one function for all five download paths fetches `SHA256SUMS` and `SHA256SUMS.sig`, verifies
   them, selects the one checksum line for the asset, compares `--sha256` when given, and only then fetches the archive.
   The archive hash is still checked before unpacking.
4. **JSON without python3 or jq**: use `python3` only when it runs (on macOS never start the stub, because it opens an
   install dialog: the folder xcode-select names must hold a python3), then `jq`, then Perl's core `JSON::PP` with the same strict rules.
5. **Tests**: `scripts/release/installer-ed25519.test.ts` extracts the Perl program from both installers, requires equal
   text and no module but `strict`, and runs RFC 8032 vectors, random Node signatures, bit flips, S+L, S=L, off-curve and
   non-canonical points, truncated input and an empty program. `scripts/test-install-goat2-server.sh` runs with the
   restricted PATH and proves that no archive request happens before verification. `pen-install-trust.test.ts` gets the
   same built-in cases. Signing in tests uses Node, not the machine's OpenSSL.
6. **CI**: Linux in `Repo Hygiene`, which every pull request runs and `PR Fast Gate` requires. macOS in `macOS lint & tests`
   (part of the release-required `Cross-platform` check) and in the opt-in `PR macOS lint & tests`. The CI policy forbids new
   macOS `pull_request` jobs, so a pull request without `ci:macos` does not run the macOS half. Ubuntu has OpenSSL 3 in
   `/usr/bin`, so the tests also run with stand-ins that leave only Perl.
7. **Docs**: Windows command uses `-Channel nightly`; `docs/RELEASE.md` states the verifier order.

Out of scope: `install-goat2-server.ps1` has its own verifier and still downloads the archive first; `install-rust.sh`
checks an unsigned `SHA256SUMS-rust` (opt-in, not published).

## Plan audit

Independent audit (Claude Opus 5.6, high): FAIL with two P1, both taken into the plan above before the final code. P1-1: a
failed hash command must never become k = 0. P1-2: the python3 stub guard and "missing" had to cover the signature step
too. Also taken: the word `verified` for Python, limb bounds with direct tests, all four JSON readers, a no-verifier case
without Perl in reach, request order on every path. Its CI finding is moot: no new job, so no skipped job to accept.

## Proofs (2026-12-24)

- Fails before: with the baseline installers the new server harness stops at the first signed archive (`No module named
  'cryptography'`), and the Pen test fails its first system PATH case with `SHA256SUMS verification requires OpenSSL 3+ or
  Python 3 with the cryptography package`.
- macOS 27, system PATH: `node --test scripts/release/installer-ed25519.test.ts scripts/release/pen-install-trust.test.ts`
  9 passed; `sh scripts/test-install-goat2-server.sh` passed; the live Nightly `goat2-v0.1.0-nightly.20261224.2` installed
  with `--no-service` into a scratch home and `goat2-host version` answered.
- Ubuntu 24.04 (OpenSSL 3.0.13): the same tests passed, including real `flock` and the systemd linger case.
- `cargo test --locked -p goat2-host-service --lib -- ssh:: update::` 305 passed (the host embeds the installer).

The server harness had never run in CI and failed on macOS at the baseline for two reasons of its own: a libatomic case that
only Linux explains, and `NAME=value function` leaving the variable set in macOS `sh`. Both are fixed.

## Code review

Independent security review of `e24b42cc0ef` (Claude Opus 5.6, high): FAIL with one P1, no path that installs an unverified
download. P1: `cryptography` before 3.1 (Ubuntu 20.04 has 2.8) requires a backend argument; the TypeError counted as a
refusal, so a valid release was refused. Fixed: the argument is passed, only `InvalidSignature` is a refusal, and any other
Python error goes on to Perl. New stand-ins for both installers failed before the fix. P3 fixed: the python3 stub guard
ignores doubled slashes in `PATH`. P3 left: `curl` may follow a redirect from https to http, as before; the signature still
covers the content.

## Open

- The installers people download from `goat-si/goat2-releases` change only with the next published release. An installed
  host carries the old copy for Add a machine until it is updated.
- A signed `SHA256SUMS` does not name its release, so a server could offer an older signed release under a newer tag. The
  installer did not check this before either.
- NOT RUN: macOS 13 or 14, a Mac without developer tools (covered by stand-ins), a Linux with OpenSSL 1, the Windows command.
- NOT RUN: `pen/scripts/installcheck.sh` (needs a Go build and running nodes).
