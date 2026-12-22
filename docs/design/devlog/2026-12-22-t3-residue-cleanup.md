# T3 Code residue cleanup

## Goal

GOAT 2 started from T3 Code and still named itself T3 Code in places. Everything GOAT 2 sends, writes or names itself now says `goat2` or `GOAT 2`. Old spellings stay readable wherever people already have data or links that use them.

## What changed

- Identities sent to providers and MCP Apps: Claude entrypoint, Grok referrer and probe, Muse client info, and the MCP App host info and user agent on web, React Native, iOS and Android.
- Names written to disk or exported: script environment variables, pull request checkout branches, OpenCode message ids, the head-move commit trailer, the Git merge-base key and device session ids.
- Internal ids: icon and logo ids, message attribution, drag types, help anchors and cache folders.
- Test fixtures that used T3 Code as sample data.

## Decisions

- The Codex originator stays `T3 Code` here. `crates/goat2-engine-codex/src/protocol/client.rs` keeps the constant and a test holds it. It moves in a separate pull request after OpenCodex recognises `goat2`.
- `credentialOwner` is still written as `t3`. Readers accept `goat2` from this change on, so the writer can switch once every peer has it.
- GOAT 2 writes only `goat2-merge-base`. It still reads `t3-merge-base`. GOAT 1 does not read the new key and falls back to the default branch for branches GOAT 2 creates.
- Each generation of merge-base keys resolves as a pair, so a stale old ref cannot override a new base.
- Closing a device session also removes the credential file an earlier build left under the old name.
- `T3CODE_PROJECT_ROOT` and `T3CODE_WORKTREE_PATH` are removed from scripts and terminals, so a value inherited from GOAT 1 cannot name another project's folder.
- A fork pull request reuses any branch that already carries its marker, including fallback names.
- A session mode saved as `_t3/session-mode` is still accepted by the host. The apps show the default until it is picked again.

## Remaining matches

A scan of the tracked tree assigns every remaining match a reason. None is unexplained. The reasons are recorded test transcripts and signed fixtures, dated records, licence and provenance text, third-party artifacts, readers of older links, tool names and stored keys, environment scrubbing, the held Codex originator, and `T3` used as a test id or tier.

## Verification

See the pull request for commands and results on the exact head.

- The Codex model list was compared with a real ChatGPT login, without OpenCodex. `T3 Code`, `goat2` and no override returned the same 13 models.
- NOT RUN: comparison of fast mode in a real Codex turn. It is required before the originator changes.
