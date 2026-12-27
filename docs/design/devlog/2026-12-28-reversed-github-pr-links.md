# Reversed GitHub pull request links

On baseline `e1850487315` the web chat renderer and native Rust parser both showed the address when an answer put a GitHub PR URL in the label and its matching number in the destination. The desktop treated the destination as a document fragment. Both focused regression tests failed with the URL instead of the number.

## Decision

Commit `f7ae40497f6` on `fix/repair-reversed-github-pr-links` repairs only plain HTTPS GitHub PR labels whose number exactly matches the fragment. The existing click handlers receive the actual PR URL. The source message and watch event remain unchanged. See `apps/web/src/lib/markdown/markdownPipeline.ts:780` and `crates/goat2-client-markdown/src/inline/mod.rs:751`. The native link keeps its source span and the displayed number maps to the fragment.

## Verification

- Observed 207 web tests passing across the markdown and link suites. The Chromium link suite passed all 3 tests including a click through the desktop bridge test double at `apps/web/src/components/chat/ChatMarkdownLinks.browser.test.tsx:74`.
- Observed 99 tests passing in `cargo test --locked -p goat2-client-markdown`, including rich text, source offsets, mismatched destinations and streaming split points.
- Web typecheck, ratchets, i18n, crate formatting, clippy and discipline passed.
- NOT RUN: packaged Electron, iOS and Android app builds or device interactions. No release.
