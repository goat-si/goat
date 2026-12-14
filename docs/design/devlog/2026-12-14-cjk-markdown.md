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

## Review follow-up

The first review of `f90aabb815` found that the Notes preview passes through raw Markdown. Its task matcher could strip delimiters still visible beside a link. The linked task reproduced a refused tap. Two more regressions reproduced on nested strike around strong inline code and on a literal backslash before the closing code marker. The second review provider returned HTTP 429 without a verdict on that revision.

`af3b61930e` gives the preview and tap matcher the same display copy, uses the original checkbox slot for writes and tests the resulting outbox body. Propagating boundary eligibility into adjacent nested runs keeps the inner code bold. Both native token indexes now include backticks after backslashes. Observed 200 focused tests passing via `pnpm -C apps/mobile test NoteRouteScreen.test.tsx note-markdown.test.ts markdownDocument.test.ts`, Swift 25 and Kotlin 1,566 core checks, and four successful Hermes module compilations.

## Code before dollar pairing

At `5e37ddc125`, Astra confirmed the checkbox repair with zero P0/P1. Grok identified an earlier dollar pairing with the dollar in a later code span. Reproduced in a Swift probe and red tests in all three native parsers. A price followed by inline code also suppressed the next MD4C CJK repair.

`6512bdf32e` indexes equal-width backticks before pairing dollars and skips code contents. A formula with an actual closing dollar outside the code remains opaque. The enriched display copy also coalesces tightly nested mixed underscore and asterisk emphasis. Observed 29 Swift core checks, 1,570 Kotlin core checks, Android compilation, 12 Rust inline tests, 171 mobile focused tests, 73 shared tests and shared typecheck passing, including the price, real formula and mixed-run regressions. The simulator requirement is unchanged.

At `f110107a94` an enriched-parser follow-up exposed a real formula surrounding a backtick span. A dollar inside code was skipped but the opening formula was forgotten. The new tests reproduced edits to formula bytes and unstyled trailing prose. Retain pending edits until a matching outside delimiter closes, discard only the enclosed edits, and observe native opener and closer eligibility when a price precedes a formula. Observed 78 shared and 172 mobile focused tests passing, including the new negative and trailing-prose cases.

At `78b0ff9db0` the shipped enriched WASM returned plain text when a closing dollar immediately preceded a Korean particle. Preserve the apparent formula in that case too. Reproduced the changed bytes and verified a matrix with prices, single and double dollars, Latin and Korean initial characters, three particles and a following emphasis span. Observed 79 shared and 172 mobile focused tests passing.
