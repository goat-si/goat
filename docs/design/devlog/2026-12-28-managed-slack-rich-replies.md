# Managed Slack replies as rich text

## Goal

Replies through the one-click "GOAT Channels" Slack app show bold, lists, links and code as Slack formats them. People can be mentioned, a reply never pings a whole channel, and a link only GOAT opens shows its title.

## Baseline & Audit Evidence

Baseline `9c315f11d92` (2026-12-28).

- Reported by the owner with a screenshot: replies show literal `**bold**`, `- ` and `[title](goat-thread://v1/...)`.
- Observed in code: `flush_managed_slack` (`crates/goat2-host-channels/src/unified_outbox.rs:669`) built `chat.postMessage` by hand with the reply as plain `text`. Personal bots already went through `deliver_outbound` (`slack_native/messages.rs:256`), which posts a `markdown` block and falls back to chunked mrkdwn.
- Observed in code: the fallback escaped every `<` and `>`, so `<@U...>` became literal text. The row splitter cut code blocks and links in half.
- Observed in code: the Discord and Telegram formatters handled bold, code and web links, and printed GOAT links raw.
- Slack's documentation: a `markdown` block takes standard Markdown, 12,000 characters per message. `chat.postMessage` unfurls links by default. It does not say what happens to `<@U...>` or `<!channel>` in the block.
- Reported by others after reading real messages back: `<@U...>` in the block becomes a real mention, and bold next to Korean, Chinese or Japanese text renders there while mrkdwn prints the asterisks (yc-software/qm#651, also renai-labs/ren#307 and sf8193/hydra#1039).

## Decisions

1. The managed flush calls `deliver_outbound`. The hand-built body is gone. The mapping of errors to retry, ambiguous and permanent is unchanged.
2. A reply that needs several fallback messages and fails after the first is ambiguous and never sent again. A refused block posts nothing, so `post_started` is cleared before the fallback and a lease lost in between leaves the reply pending.
3. Link previews are now off for managed replies, as they already were for personal bots.
4. `<!channel>`, `<!here>`, `<!everyone>` and typed `@channel`, `@here`, `@everyone` get a zero-width space. Before, the `<!...>` forms in a managed reply reached Slack as live syntax. Now they stay readable and ping nobody. The explicit `slack.send` tool is unchanged.
5. `<@U...>` and `<#C...>` stay live in the block and in the fallback. A user group (`<!subteam^...>`) goes into the block unchanged and is literal text in the fallback.
6. GOAT links become their title in Slack, Discord and Telegram, also in Telegram's plain-text fallback. No web address is invented. Links inside code stay as written.
7. Live Slack streams get the same preparation. An unfinished link or mention at the end waits for the rest. The stream's record keeps raw offsets, so the outbox still recognises a shown answer.
8. Outbox rows are cut by the fence-aware `chunk_slack_message`. `slack/chunk.rs` had no other use and is deleted. Rows an older version already queued with other cuts are kept and only completed, so an update in between repeats nothing. The rest of a stream that broke inside a code block opens the block again.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `fix/managed-slack-rich-replies` | managed Slack replies lane | everything above | see the pull request |

## Verification Proofs

On the working tree over the baseline, Linux.

- The new managed flush test fails on the baseline: the request has no `blocks` and `text` is the raw reply.
- `cargo test --locked -p goat2-host-channels` -> 552 passed, 0 failed.
- `cargo clippy --locked -p goat2-host-channels --all-targets -- -D warnings` -> exit 0.
- `cargo test --locked -p goat2-host-bot --lib slack` -> 10 passed, 0 failed (its other tests were not run).
- Plan audit by gpt-6.1-terra (xhigh): two P1 findings, Telegram's plain-text fallback and the code block of a broken stream, both fixed above.
- Code review by gpt-6.1-terra (xhigh), two rounds. Round 1 found two P1: fence marks in the middle of a line ended a reopened code block, and rows queued before an update could be repeated. Round 2 confirmed both fixes and found one more P1, indentation lost after such a row. It is fixed with the reviewer's input as a test. There was no third round (two at most).
- `node scripts/check-ratchets.ts`, `check-discipline.ts` and `check-regex-linear.ts` -> pass.

NOT RUN: a live Slack, Discord or Telegram message. macOS and Windows. The full workspace suite.

## Open Gaps

- Rendering in a real workspace is unproven, above all `<@U...>` in the block. Next step: the owner sends one reply with bold text, a list, a mention and a thread link after the release.
- In the mrkdwn fallback, bold that touches Korean text may still show its asterisks. This is a limit of mrkdwn, and the fallback runs only when Slack refuses the block.
- A bare `goat-thread://v1/...` address without a title stays as text.
