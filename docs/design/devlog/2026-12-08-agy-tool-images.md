# Antigravity tool rows show offloaded images (lane AGY-IMG)

## Goal
When Antigravity saves the image a tool returned (an MCP tool image, a `view_file` image, a browser screenshot) into
its own brain folder and leaves only the path in the tool result, the GOAT tool row shows the picture inline, the way a
Codex `view_image` row does, on web and mobile. The text result stays.

## Baseline & Audit Evidence
Baseline `origin/goat2` 59e994b74 (2026-12-08); rebased onto the latest `origin/goat2` before the PR.

- Reported (web, untrusted): agy 1.5.15 writes external MCP tool images to `.system_generated/steps/<n>/media_<k>.<ext>`
  and replaces them with `[Resource offloaded to file:///.../media_0.jpg]` (opencode-antigravity-bridge issue 86);
  T3 Code issue 24969 reports the same for `preview_snapshot` (`media_0.png`). A bare `[image: media_0.png]` form is
  also reported; it names no folder and stays text.
- Inferred from code: Codex reads the viewed file in the engine and emits `{"type":"image","mimeType","data"}`
  (`crates/goat2-engine-codex/src/detail.rs` `load_raster_image_block`); the host stores it as a thread blob
  (`crates/goat2-host-core/src/core/tool_images.rs`); web reads image blocks from an output array or an MCP
  `content` list (`apps/web/src/v1/packages/shared/src/toolOutput.ts` `toolOutputImageBlocks`).
- Inferred from code: the Antigravity flavor strips inline image bytes from tool payloads
  (`crates/goat2-engine-acp/src/agents/antigravity_protocol.rs` `sanitize_value`), so the path is the only way the image
  reaches GOAT; the ACP projector builds finished rows in `TurnProjector::write_tool` (`crates/goat2-engine-acp/src/items.rs`).
- GOAT 1: no handling of offloaded brain media; ACP read rows set `viewedImagePath` for workspace images only
  (`packages/provider-acp/src/server/subagentTranscript.ts:183-198` in the GOAT 1 reference tree).

## Decisions
- Coordinator approved the plan (2026-12-08): `file://` and plain-path forms including Windows and percent-encoding,
  bracket stripping, the hook after redaction, the host's thread media refusals, an anchored no-follow walk with an
  identity recheck, the 10 MiB cap, a content sniff, the Codex image block shape; the bare form stays text.
- Only the part after this session's `antigravity-acp/brain/<session>/` is used, opened under GOAT's own path to that
  folder (`crates/goat2-engine-acp/src/agents/antigravity_media.rs`). Refused: `.`/`..`, `:`, `%`, `.git`,
  `.system_generated/{logs,subagents}`, non-image extensions, links (every folder opened `O_NOFOLLOW` from `/`),
  hard links (`nlink == 1`), FIFOs/devices, files over 10 MiB or past the row's 32 MiB, bytes that do not sniff as the
  extension's type. Windows reads nothing (no `openat`; the host's thread media refuses these files there too).
- Images join the output after redaction (`append_tool_images`), so credential rules never touch image bytes; a text
  output becomes `[text block, images]`, a block list or MCP `content` list gets them appended, another object stays
  as `structuredContent`; an omitted output stays omitted.
- Review R1 (Codex gpt-6.1-terra xhigh) P1: repeated prefixes made parsing quadratic; fixed with an attempt bound
  (64), a 4 KiB look-ahead and `splitn`. P2 fixed forward: no extraction for omitted output, no read past the row's
  bytes left. The reads stay on the update path to keep event order (bounded to 32 MiB per row). R2: APPROVE.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_agy_tool_images` | AGY-IMG | engine + web test + devlog | see PR (2026-12-08) |

## Verification Proofs
Observed on the branch (Linux lane VM):
- `cargo test -p goat2-engine-acp --test antigravity offloaded_tool_media` failed before the change (0 images on the
  `shot` row) and passes after.
- `cargo test -p goat2-engine-acp`: all suites pass; `cargo clippy -p goat2-engine-acp --all-targets -- -D warnings`
  clean; `cargo fmt --check` clean.
- `cargo test -p goat2-host-assets`: pass.
- `apps/web` vitest `src/v1/seam/goat2/timeline/toolImageOutput.test.tsx`: 2 passed; `pnpm -r typecheck` pass;
  `pnpm check:ratchets` PASS; `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Light/dark before/after screenshots from the web prototype with a temporary scene (not committed), on the evidence branch.

NOT RUN: live Antigravity check on a Mac signed in to Antigravity (asked the coordinator to dispatch it);
mobile simulator check (mobile reads the same tool image blocks through client-runtime `mediaMethods.ts`, unchanged);
Windows (reads nothing there by design).

## Open Gaps
1. Live check with a signed-in Antigravity on macOS: confirm the exact path text agy writes today matches one of the
   handled forms (plain path or `file://` link).
2. Command and file-edit rows cannot carry images (no image field in their contract); only generic tool and MCP rows do.
3. Reads run on the update path (bounded); moving them to a blocking worker needs ordered emission.
