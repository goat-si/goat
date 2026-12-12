# Confirm incoming Pen pairing links on mobile

- Issue [#5772](https://github.com/goat-si/goat/issues/5772). Reported build `41e5670357fad55acd4e924e289dfd165220ade7`. Implementation base `f7d5f8abf8c254178b6d6c088347715204b4ffb0`.
- Incoming Pen deep links use the same QR decoder and compiled relay list as pairing. The invite contains no machine name. The pre-dial card displays the first direct address or the node ID and marks it unverified. Continue starts the existing pairing flow. The SAS instructions retain the selected identifier. Cancelling never creates a pairing controller.
- The screen regressions exercise production and development links, replacement links with a different address, cancel, repeat renders, invalid input, and the same machine on the code card. The focused suites passed 122 tests.
- Fast TypeScript caught an unguarded Enter key in the extracted DOM test harness. The mock now ignores Enter during IME composition, including the legacy key code 229. `pnpm lint:oxlint` and 121 focused mobile tests passed after the change.
- NOT RUN: iOS Release Hermes launch and screenshot on Linux, physical two-machine pairing, Cargo tests and Clippy for this TypeScript diff. Codex is excluded by the E2E instructions.
