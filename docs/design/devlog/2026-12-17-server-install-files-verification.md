# Server installation and Files verification

## Scope

Base `c4cd423907fc5979bfb01af3fe264875222c1eaf`. On this base the installer test
accepted an unsigned fixture, and the linked checkout test observed its filter marker.

## Decisions

- `aa0b4f0e07`, `scripts/install-goat2-server.sh:66`. Check the exact release manifest
  with the key from `apps/desktop/resources/release-public-key.pem` before archive
  extraction. Downloads require the signature even with a supplied digest. Local
  callers can still supply an independent digest. Verification needs OpenSSL 3 or
  Python 3 with cryptography available in isolated mode.
- `bbc9bd22e3`, `crates/goat2-host-assets/src/files/ignore_rules.rs:77` and
  `crates/goat2-host-assets/src/files/git_status.rs:20`. Share Git read restrictions
  and give status a temporary Git directory. Use the checkout index, objects, HEAD
  and ignore rules. Status skips submodule inspection and custom conversion drivers,
  so its badges can differ from an interactive Git session.

## Local verification

Observed on the implementation in `bbc9bd22e3`.

- `sh scripts/test-install-goat2-server.sh` passed with OpenSSL and again with
  the Python verifier selected. Rejected fixtures left no execution markers.
- `node --test scripts/release/install-script-trust.test.ts scripts/release/fetch-server-runtime.test.ts`
  passed four cases. NOT RUN: four PowerShell cases because pwsh was unavailable.
- `cargo test -p goat2-host-assets --all-targets` passed 300 unit and 18 integration
  tests, including linked checkouts, split indexes and ignore rules.
- `cargo clippy -p goat2-host-assets --all-targets -- -D warnings`, `cargo fmt --check`,
  `pnpm check:ratchets`, `python3 scripts/check-layers.py --manifests`,
  `node scripts/check-discipline.ts c4cd423907fc5979bfb01af3fe264875222c1eaf HEAD`
  and `git diff --check` passed. Host source stayed at 14,317 of 14,339 lines.
