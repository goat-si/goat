# Tool images for every engine (lane ENG-MEDIA)

## Goal
After AGY-IMG (#4432, `595365896b`) every engine's tool row shows the image a tool returned, the way a Codex
`view_image` row does: an MCP image, a screenshot, a read of an image file, a generated image. The text result
stays. Owner request 2026-12-08: audit Claude, Cursor, OpenCode, Pi, OmO, Muse Code, Grok, fx, the ACP registry
agents (Hermes, Copilot and the rest) and Codex, then fix the gaps with #4432's pieces.

## Baseline & Audit Evidence
Baseline `origin/goat2` `595365896b` (2026-12-08). GOAT 1 reference: `origin/dev` `905c3e48af`.

Live runs on the lane Mac (scratch folders under `~/.cache/goat2/scratch/eng-media`, a stdio MCP server whose one tool
returns text plus a PNG, and a workspace PNG to read):
- Copilot CLI 1.0.40 (`copilot --acp`, model gpt-4.1): a read of `blue.png` is a `kind: "read"` tool call with the
  path in `locations` and `rawInput.path`, and the result is text only:
  `rawOutput: {"content": "Viewed image file successfully.", "detailedContent": "Viewed image file at path ..."}`.
- Claude Code 2.1.281 (the owner's own transcripts): a `Read` of an image keeps the bytes as
  `tool_use_result: {"type": "image", "file": {"base64", "type", "originalSize", "dimensions"}}` while the result
  block holds an Anthropic image block; an MCP screenshot's `tool_use_result` is the block list itself.
- OpenCode 1 (the owner's stored parts): a `read` of an image stores output `Image read successfully` and
  `attachments: [{type: "file", mime: "image/png", url: "data:image/png;base64,..."}]`.
- Codex 0.167 ran (`codex exec --json`); its `view_image`, image generation and MCP rows are already handled in code.
- Not runnable here: Claude (its local auth proxy refused connections), Grok 1.0.92 (401, not signed in), Gemini
  (no key), Cursor (not signed in), Muse (402 billing), Pi/OmO (Pi's only key revoked; `omo` runtime missing),
  Hermes and fx (not installed).

| Engine | Image path in | GOAT showed before | Evidence | Gap | Fix | GOAT 1 |
|---|---|---|---|---|---|---|
| Codex | MCP image blocks; `imageView` / `imageGeneration` name a file (generated images in Codex's own `generated_images` folder) | the image | `crates/goat2-engine-codex/src/detail.rs:376`, `engine/actor_notifications.rs:318` | none | none | CodexAdapterV2.ts:4371, 4721 |
| Antigravity | offloaded to its brain folder, path in the text | the image (#4432) | `agents/antigravity_media.rs` | none | reader moved to goat2-engine-api, behaviour unchanged | no handling |
| Claude | result block image; `Read` keeps bytes in `tool_use_result.file.base64`; MCP with structured output keeps the object | MCP list: the image. `Read`: no image, the base64 as JSON text. MCP with structured output: no image | transcripts above; `crates/goat2-engine-claude/src/items.rs:625` (stored output prefers `tool_use_result`) | Read and structured MCP images lost | `items::result_block_images` (`items.rs:638`) joins them after redaction; the Read bytes are dropped from the structured copy | Read: `viewedImagePath` for workspace images (ClaudeAdapterV2.ts:3496-3502); MCP: `mcpToolResultWithRawImages` (shared/toolOutput.ts:442-451) |
| ACP: Copilot, Grok, fx, Hermes, Gemini, every registry agent | an ACP image content block, an MCP image in `rawOutput`, or a read row naming a workspace file | text only (images dropped by `final_output_text`) | Copilot run above; `crates/goat2-engine-acp/src/items.rs` `tool_body` / `tool_output_text` | inline images and workspace reads lost | `inline_result_images` (`items.rs:1321`) and `workspace_read_image` (`items.rs:1365`) in `write_tool` | image content as text `[ACP image (...)]` (runtimeModel.ts:358-361); workspace `viewedImagePath` in subagent transcripts (subagentTranscript.ts:183-198) |
| OpenCode 1 | `attachments` data URLs beside the text (reads and MCP) | text only | stored parts above; `apps/engine-helper/src/engines/opencode/project.ts:7` (output text only) | attachments lost (a GOAT 1 regression) | `attachmentImages` (`project.ts:19`) | `openCodeToolOutputWithImages` (provider-opencode toolItems.ts:56-79) |
| OpenCode 2 | `file` parts with data URIs | the image | `opencode2/project.ts:82` | none | none | toolItems.ts:83-86 |
| Cursor | MCP `{image}` parts; `generateImage` returns `{filePath, imageData}` (SDK 1.2.0 `GenerateImageSuccessSchema`) | MCP: the image. generateImage: a file row, no image | `cursor/projection.ts:196`; SDK types | generated image not shown | a `generateImage` tool row with the path and the image (`projection.ts:155`) | MCP image (provider-cursor toolOutput.ts:5-13); generateImage as a file change (turnProjection.ts:307-310) |
| Pi / OmO | read and MCP image blocks in `content` | the image | `crates/goat2-engine-sdk/src/pi/events.rs:203`; extension `pi-goat-mcp-extension.ts:166` | none | none | provider-pi mcpExtensionSource.ts:201-202 |
| Muse | `modelVisibleContent` metadata (type, mediaType, path) without bytes; bytes behind `item/readOutput` | text only | `@muse-code/sdk` 1.4.6 `msp.d.ts` (ModelVisibleContent, OutputRef); `muse/presentation.ts:8` | not confirmed: where the path points and what `readOutput` serves | none (needs a signed-in Muse run) | no handling |

Files agents keep in their own folder that the person never sees: Claude Code's large tool outputs
(`projects/<project>/<session>/tool-results/`, text with the path in the result), OpenCode's `tool-output/`
(text), Codex's `generated_images/` (shown), Antigravity's brain folder (shown since #4432), Cursor's run `/tmp` for
spilled MCP output and generated images (the image now comes inline), Muse's stored outputs (above). The text ones stay
text: their rows already carry the preview and the path.

## Decisions
- The safe reader of #4432 moved to `crates/goat2-engine-api/src/tool_media.rs` so every Rust driver shares it:
  anchored `O_NOFOLLOW` walk from `/` along the canonical root, `fstatat` then open and identity recheck, one
  link only, 10 MiB per file, at most 8 images and 32 MiB per row, the bytes must sniff as the extension's type,
  plain names only (no `.`, `..`, separators, `:`, `%`, control characters, `.git`). Windows reads nothing.
  Antigravity keeps its own location parsing and brain-folder rules and now calls this reader.
- ACP: a read row's image is read only from the thread's workspace (the session `cwd`), only for a finished
  `kind: "read"` row, from `locations[].path` or `rawInput` path keys; order: flavor images (Antigravity), then
  inline images, then the workspace read. A row whose output already holds an image is left alone. Images join
  after redaction, as in #4432.
- Claude: images from the result block join only when the stored output has none; the Read bytes are removed from the
  structured copy so they travel once.
- Helper engines (TypeScript): bytes arrive inline, so no file is read there; base64 is checked and the type comes from
  the bytes (`apps/engine-helper/src/toolImages.ts`). Remote URLs and paths in attachments are never fetched.
- Review R1 (Codex gpt-6.1-terra xhigh), two P1s fixed with regressions that fail on the R1 head:
  screen and code-run rows keep their own output rules, so no image is attached to them (ACP and Claude); the
  workspace's canonical path is pinned when the ACP session starts and walked as given, so a workspace later
  replaced by a link reads nothing (the reader no longer resolves the root on each read). P2 fixed: OpenCode
  attachments are checked one at a time within 8 images and 32 MiB, so the text is never lost to them. P2 left open:
  the helper's deep redaction runs over image base64 too (gap 4).
- Review R2 found one more P1: a workspace renamed aside and replaced by another real folder at the same path was still
  read. The ACP session now pins the workspace's canonical path and its device and inode
  (goat2-engine-api `tool_media::PinnedRoot`); every read walks that path without following links and reads nothing
  unless the folder it reaches is the pinned one. Antigravity pins its profile the same way per row. Regressions for
  both replacements (link and real folder) fail on the R2 head and pass now; this closed the two allowed rounds, so the
  fix was checked locally (tests, clippy) without a third review. P2 fixed: OpenCode images get only the room the
  text leaves under the output bound.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_engine_tool_media_audit` | ENG-MEDIA | engine-api, ACP, Claude, helper, web test, devlog | see PR (2026-12-08) |

## Verification Proofs
Red before the fix (base source, new tests), green after:
- `cargo test -p goat2-engine-acp --test tool_images`: both tests failed on base (0 images), pass now.
- `cargo test -p goat2-engine-claude --test tool_images`: failed on base (Read row had 0 images), passes now.
- `node --test apps/engine-helper/test/tool-images.test.ts`: both failed on base, pass now.
- `cargo test -p goat2-engine-api -p goat2-engine-acp -p goat2-engine-claude`: pass. Clippy `-D warnings` on the three
  crates: clean. `cargo fmt`: clean.
- `apps/engine-helper` `node --test test/*.test.ts`: 657 pass. `apps/web` vitest `toolImageOutput.test.tsx`: 6 pass
  (one row per new output shape). `pnpm -r typecheck`: pass. `pnpm check:ratchets`: PASS.

NOT RUN: live runs with signed-in Claude, Grok, Gemini, Cursor, Muse, Pi/OmO, Hermes and fx (reasons above); Windows
build (reads nothing there by design); mobile simulator (mobile reads the same stored image blocks).

## Open Gaps
1. Muse: confirm with a signed-in run what `modelVisibleContent[].path` names and whether `item/readOutput` serves
   the image bytes; then show them the same way.
   Follow-up 2026-12-08: still blocked. The `muse` provider instance is disabled on this lane host and on mbp-hub
   (`provider.diagnose`: enabling is a person's action), the CLI's meta provider answered 402 (billing), and the
   stored Muse sessions on this Mac hold no image tool calls.
2. ACP agents that answer a read with an image outside the workspace (their own cache) stay text until one is seen.
3. Command and file-change rows still cannot carry images (no image field in their contract).
4. Fixed 2026-12-08: the engine helper's redaction (`apps/engine-helper/src/redact.ts` `createSafeHost`) drops an
   image block whose base64 holds a known secret as `{"type": "image_omitted", "reason": "redacted"}`, wherever it
   sits (output, input, nested), instead of replacing bytes inside it; other images pass unchanged and text is
   redacted as before. A first version exempted image bytes from redaction; the review (Codex gpt-6.1-terra xhigh)
   found a planted secret after a valid header would pass (P1), so no image bytes skip redaction now
   (`apps/engine-helper/test/tool-images.test.ts`, failed before the fix).
