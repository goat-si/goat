# Media Studio options: host contract and mapping (PR1, lane H)

## Goal

Media Studio can offer real generation options: rendering effort (quality), output format and
documented output sizes per model. Choosing an aspect ratio on OpenAI changes the request.
Results and library items remember the options they were made with. Older hosts and clients keep
working. This is PR1 of a four-PR stack (host, client, UI, gallery).

## Baseline & Audit Evidence

Baseline `goat2` at `0d6a765007` (2026-12-23).

- Observed (read at baseline): `crates/goat2-host-media-gen/src/providers/openai.rs` sent only
  `resolution` as `size` and never read `aspect_ratio`, while the profile advertised seven ratios.
  Choosing 16:9 had no effect.
- Observed: the image profiles advertised `8K` (Google) and `1.5k` (xAI), which the vendor docs
  do not list.
- Observed: `outputFormat` was accepted on every route but only OpenAI forwarded it, so Google,
  xAI and the CLI routes returned PNG whatever was asked.
- Observed: CLI routes (`codex_cli`, `antigravity_cli`, `grok_cli`) pass the ratio only as prompt
  text and offer no resolution.
- Vendor documentation used for the lists (checked 2026-12-23):
  - OpenAI Images API, Create image (`size`: auto, 1024x1024, 1536x1024, 1024x1536):
    https://platform.openai.com/docs/api-reference/images/create
  - OpenAI image generation guide (`quality` auto, low, medium, high; `output_format` png, jpeg,
    webp; transparent background needs png or webp):
    https://developers.openai.com/api/docs/guides/image-generation
  - Gemini image generation (`image_size` 1K, 2K, 4K):
    https://ai.google.dev/gemini-api/docs/image-generation
  - xAI image generation (`resolution` 1k, 2k; `quality` auto, low, medium for
    grok-imagine-image-2.0): https://docs.grok.com/developers/model-capabilities/images/generation

## Decisions

- Contract fields are optional on the wire (`serde(default, skip_serializing_if)`): absent means
  no choice, absent `outputSizesApproximate` means false (plan audit from the origin thread).
- OpenAI advertises only 1:1, 3:2 and 2:3, the ratios of its three named sizes. A ratio alone sends
  its size. A ratio plus the matching pixel size passes (the client sends this pair for older
  hosts). A ratio plus a different pixel size is a `param_conflict` before any billable call.
  `auto` with a ratio sends the ratio's size. Side effect: automatic routing now sends 16:9, 9:16,
  4:3 and 3:4 requests to another ready provider.
- Lists that could not be verified stay empty: Gemini qualities, formats and sizes; xAI formats and
  sizes; quality for the older `grok-imagine-image`; every video model.
- An explicit `quality` on a model without qualities is refused before spending (lane H decision).
- `outputFormat` png, jpeg and webp stay accepted on every image route, as at baseline. Only
  OpenAI lists formats and receives the value. Grok CLI uses it in its prompt. Gemini, xAI, Codex
  and Antigravity return their own format. The recorded `outputFormat` on results and library
  items is the actual format read from the file bytes (origin review and reviewer P1, 2026-12-23).
- A route without resolution tiers (the CLI routes) neither sends nor records a resolution.
- `svg` is removed from the MCP catalog `outputFormat` enum: validation always refused it.
- `service.rs` stays under the 1000-line ratchet: the recorded options are built by
  `OutputOptions::image` and `OutputOptions::video` in `service_persist.rs`.
- `codex_cli` (owner decision, 2026-12-23): seven target sizes with `outputSizesApproximate`
  (1:1 1024x1024, 3:2 1536x1024, 2:3 1024x1536, 4:3 1360x1024, 3:4 1024x1360, 16:9 1824x1024,
  9:16 1024x1824) and a prompt line that names the orientation, the ratio and the target pixels,
  and rules out the wrong orientation, for generate and edit. No size line without a ratio. The
  result is never cropped or rejected; width and height come from the file. `antigravity_cli`
  and `grok_cli` keep empty resolutions and sizes. Grok CLI video resolution stays prompt text only.
- The library index stays at version 1 (an older host quarantines other versions).
- `transparentBackground` on a library item mirrors the result: true when the output has alpha,
  false when it came back opaque, absent when not requested.
- `MEDIA_GENERATED_IMAGE_MAX_BYTES` is not raised (peer proxy and thread blob limits share it).

## 20 MiB generated image cap

- Inferred from docs: OpenAI tops out at 1536x1024 (about 4.5 MiB raw RGB), xAI 2k and the codex
  targets are of the same order, so they stay far under 20 MiB.
- Observed (local measurement, Pillow, no provider call): a 4096x4096 PNG, the size of a Gemini 1:1
  4K output, came out at 16.5 to 37.4 MiB for photo-like content with grain, and 48 MiB for noise.
- Conclusion: a Gemini 4K PNG can exceed the cap and then fails after the paid call. No small safe
  fix exists in this slice: requesting JPEG would change the format the person asked for, and
  refusing 4K would remove a documented tier. Follow-up in Open Gaps.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_media_opts_1_host` | lane H | contract, host mapping, MCP catalog | interface `6e946b9e0a`, behaviour `5729f171de`, review fixes `2f41b7d09c` (2026-12-23) |

## Verification Proofs

On `2f41b7d09c`:

- `cargo test -p goat2-contracts` -> 968 passed, 0 failed (generated TS and schemas current).
- `cargo test -p goat2-host-media-gen` -> 84 passed, 0 failed.
- `cargo test -p goat2-host-mcp-catalog` -> 42 passed, 0 failed.
- `cargo test -p goat2-host-mcp` -> 360 passed, 0 failed (includes `registry_schema`).
- `cargo test -p goat2-host-ws --lib media_gen` -> 14 passed, 0 failed (capabilities, generate
  refusal and library listing handler tests for the new fields).
- `cargo clippy -p goat2-contracts -p goat2-host-media-gen -p goat2-host-ws -p goat2-host-mcp
  -p goat2-host-mcp-catalog --tests -- -D warnings` -> exit 0. `cargo fmt --check` on the same -> exit 0.
- `pnpm --filter @goat2/contracts-rs typecheck` -> exit 0.
- `pnpm check:ratchets` -> exit 0, `rust-file-lines-over-1000` 134 / 134.
- Independent subagent review, round 1: two P1 (format refusal for existing agent calls, line
  ratchet) fixed in the review-fix commit. P2 and P3 items taken: CLI resolution not recorded,
  actual-format field docs, `svg` enum entry removed. Remaining P2 for PR2: hide the OpenAI size
  chip when `outputSizes` is present.
- Regression proof: with the ratio mapping reverted locally,
  `options_tests::openai_request_carries_the_ratio_size_and_quality_and_records_them` fails
  (`size` is null, expected 1536x1024); restored, it passes.
- NOT RUN: real or paid generations (forbidden by the brief).
- NOT RUN: `cargo test --workspace` and full CI (out of lane scope).

## Open Gaps

1. Gemini 4K PNG output can exceed 20 MiB after the paid call. Next step: confirm the Interactions
   API output mime type at 4K, then either request a compressed format when the person did not ask
   for PNG or warn before the call.
2. Gemini and xAI pixel size tables are not published as `outputSizes` yet (not verified).
3. An `outputPath` such as `logo.jpg` receives whatever bytes came back (pre-existing). Check the
   extension against the real format in a follow-up.
4. OpenAI custom sizes (multiples of 16) are not offered. Adding 16:9 and friends needs the custom
   size limits from the docs.

