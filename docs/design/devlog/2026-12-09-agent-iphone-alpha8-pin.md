# 2026-12-09 agent-iphone pin bump to v0.1.0-alpha.8

Lane `goat2_bump_agent_iphone_alpha8` (C4 dependency pin bump).

## Change

- `crates/goat2-phone/src/pin.rs`: `RELEASE_TAG` `v0.1.0-alpha.7` -> `v0.1.0-alpha.8`, the six asset names and
  SHA-256 digests (release `goat-si/agent-iphone-releases` tag `v0.1.0-alpha.8`, source
  `lidge-jun/agent-iphone@4cf07f1db3006c37b22ee4bc549ba1e7e4a306e9`).
- `crates/goat2-phone/src/sidecar_tests.rs`: the pin test asserts the alpha.8 tag, names, digests and URLs.
- `SIDECAR_VERSION` stays `0.1.0`: the downloaded alpha.8 linux-x86_64 binary prints `agent-iphone 0.1.0`.
- Historical alpha.7 notes in `crates/goat2-host-device/src/physical_ios/native_daemon_tests.rs` describe that
  release's daemon behavior and were left as they are.

## Verification

- All six asset URLs returned HTTP 200 (`curl -fsIL`); downloaded bytes pass `sha256sum -c SHA256SUMS` 6/6, and
  `SHA256SUMS` equals the pinned digests.
- `cargo test -p goat2-phone --locked`: pass.
- Clippy, `pnpm check:ratchets`, `check-discipline` and review results are in the PR description.

NOT RUN: physical iPhone / Android device run against the alpha.8 sidecar.
