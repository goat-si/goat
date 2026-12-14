# CJK emphasis before particles

## Goal and baseline

Reproduce IMG_3393 with bold Korean prose surrounding an inline code span and a particle immediately after the closing parenthesis. Fresh base `973a4c6850`, branch `goat/bf6252a8`. Regression commit `2facc27bbe`, implementation `928a6ae4cf`.

- Observed six failures through the enriched WASM parser, five shared remark failures and both Chromium themes failing on strike. Web already passed the original star example. Rust kept the underscores in the rendered string. Both native fixtures exposed nested backticks and missing style combinations.
- At GOAT 1 `916b5ccc1b2`, `packages/shared/src/markdownCjkEmphasis.ts:112-141` also rejects an entire match for punctuation such as a plus or an underscore inside code. This extends the existing repair without a new dependency.

## Rendering paths and decisions

- Web and desktop use `apps/web/src/components/ChatMarkdown.tsx` for thread, bot, issue, PR and file previews. Extend the existing attention and GFM tokenizers at punctuation boundaries to keep offsets and stream caches intact. Align minimap and Memory reading. The separate file editor accepts flanking underscores after its code and atom pass. Memory editing already recognizes the example. Only Korean prose without Han or kana uses keep-all, with emergency wrapping for long tokens.
- Mobile thread, bot, PR, notes and files use SelectableMarkdownText and the enriched renderer. `packages/shared/src/markdownCjkEmphasis.ts` adapts matched pairs in the display copy. Unknown pairings stay literal. Preserve inline code as opaque, index the ranges once and emit edits in source order. Notes compare visible task labels and still toggle the original offset.
- The native feed parses independently of the Rust projector. Swift and Kotlin share fixtures for flat runs with composable marks, code fences, indented code and cache updates at every prefix. iOS prose uses Hangul word priority. Android keeps its default line breaker to avoid changing Japanese and Chinese phrase layout. Rust preserves raw tags and formulas and extends underscore eligibility only against punctuation.

## Verification on the implementation tree

- Observed `pnpm -C packages/shared test markdownPipeline.test.ts markdownCjkEmphasis.test.ts` 73 passed. `pnpm -C apps/mobile test markdownDocument.test.ts markdownDocument.streaming.test.ts note-markdown.test.ts` 166 passed. `pnpm -C apps/web test:browser CjkMarkdown.browser.test.tsx` passed both themes with nested strong/code, stable paragraphs and long-token containment.
- Observed `cargo test --locked -p goat2-client-markdown` 48 passed and crate Clippy clean. The Swift Foundation core ran testMarkdown with 24 checks. Kotlin core passed 1,565 checks and Android compiled 14 sources. Swift source parsing and Babel to Hermes bytecode compilation passed.
- Observed local Node medians over 19 warmed samples on base and changed source. A 12,164-character reply went from 0.776 to 0.573 ms, 512 repetitions with nested code from 6.182 to 3.382 ms. The initial extended parser on every candidate cost more. Ordinary emphasis now skips GFM and long prose skips directly to syntax characters. These are text transform samples only.
- NOT RUN: UIKit build, paired Release Hermes simulator screenshot and on-device frame timing. This host lacks the iOS Simulator SDK. Coordinator to verify the populated case on the PR head before merge.
