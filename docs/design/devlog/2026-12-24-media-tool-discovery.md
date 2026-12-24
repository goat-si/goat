# Media generation tools are discoverable in agent sessions

## Goal
An agent in any GOAT session learns, before its first tool call, that GOAT can generate and edit images
(`media.generate_image`, `media.edit_image`), which provider and model is ready, and what they can do. In the
Antigravity harness it also learns when to use them over the built-in `image-generator` subagent.

## Baseline & Audit Evidence
Baseline `origin/goat2` `b0c18a7b072`, 2026-12-24.

- Reported (owner, live Antigravity multi-agent session): agents used the harness's JPG-only `image-generator`
  subagent and never found GOAT's image tools.
- Read: `crates/goat2-host-mcp/src/mcp/listing.rs:63` `CORE_SIGNATURE_PATHS` (goat_call "Common paths", static, rendered
  text capped at 1,500 UTF-16 units, compact form shows the first 3 optional arguments in schema order) has no
  `media.*` path.
- Read: `crates/goat2-host-ports/src/core/instructions.rs` `compose_with_cells` names no `media.*` path; its Antigravity
  text (`runtime_info_text_with_paths`) covers only the native `schedule` tool.
- Read: `crates/goat2-host-mcp/src/mcp/media_gen.rs` `MediaToolGate` already hides unconfigured `media.*` tools from
  goat_describe through `MediaGenService::capabilities_live` (15 s cache, 2.4 s probe ceiling).
- Observed: prompt-budget ratchet 15,099 / 15,129 B, so new prompt text must be paid for by trimming. The ratchet
  limit stays unchanged.
- GOAT 1 comparison: `packages/contracts/src/agentSurface/surfaceEntries.ts:27` `CORE_SIGNATURES` has no media paths; GOAT 1
  has no `media.*` tools, so there is no behaviour to lift.

## Plan (class C3: MCP listing text, shared instruction context, host start path)

1. **Common paths** (goat2-host-mcp `listing.rs`). Append `media.generate_image` and `media.edit_image` to
   `CORE_SIGNATURE_PATHS`. Reorder the two schemas' properties in `catalog/media.json` so the compact form shows
   `(media.generate_image :prompt :provider? :transparentBackground? :outputPath? :clientRequestId ...)` and
   `(media.edit_image :prompt :referenceImages :provider? :transparentBackground? :outputPath? :clientRequestId ...)`.
   No schema key, type or required list changes. The list stays static like every other Common path: on a host with no
   image provider the call answers `auth_missing` and names the fix.
2. **Rules** (goat2-host-ports `instructions.rs`). New `ImageTools` (routes in the order `provider: auto` tries them,
   `transparent`, `edits`) built from `MediaCapabilitiesResponse` by a pure function: only `configured` image models count,
   `None` when there are none. `SessionInstructionsContext.images: Option<ImageTools>` renders one line in the
   orchestration section, and one more line only when the harness is Antigravity. Each capability is named only when a
   ready route has it. Nothing renders without GOAT tools or when the surface does not list the path.
3. **Readiness** (goat2-host-mcp `media_gen.rs`, goat2-host-core `HostOptions`). A new optional port,
   `HostOptions.image_tools`, answers the ready image routes for a host. It is `None` in `HostOptions::new`, so test hosts start
   no CLI and read no key, and the facade installs the real one in `server.rs` beside its other ports. The real one awaits
   `MediaGenService::capabilities_live`, the same check the session's own `tools/list` already awaits. Each CLI has
   its own 2 s limit inside the 2.4 s ceiling, so a slow CLI does not hide another one, and API key routes are always named.
   The 15 s cache means `tools/list` does not pay for the check again. There is no second "last known" state.
4. **Wiring** (goat2-host-core `actor/permit.rs`). Spawn the port's future at the top of session preparation, beside
   skill and memory gathering, and await it where the context is built. Skipped without GOAT tools. No new dependency, `Inner` field or lock.
5. **Prompt budget**. Pay for the new literals inside `instructions.rs`: merge duplicated literals (child work,
   about GOAT, artifact and pull request path lists) and shorten one artifact clause without dropping a rule. Merging
   literals lowers the ratchet count and leaves the rendered prompt the same size, so the rendered prompt still grows by the
   new lines on hosts with a ready image route. `prompt_budget.json` records that growth in the antigravity profile.
   All new text stays in the measured `instructions.rs`. `scripts/ratchets.json` stays unchanged.

### Wording rules
- "when asked for an image", as the catalog guide says, so the line never invites unrequested paid images.
- `provider` stays on auto: `auto` skips routes that lack an option, an explicit provider is refused.
- `transparentBackground` and transparent PNGs are named only when a ready route has transparency (`antigravity_cli` has none).
- Route order is the `auto` order. Open circuits do not reorder it, so the text stays stable across resumes.

### Tests, written first
- goat2-host-mcp `core_signature_tests`: both exact signatures are in goat_call's listed description, within 1,500 units.
  The exact path list pinned in `tests/registry_contract.rs` gains the two paths.
- goat2-host-ports `instructions_image_tests`: the line appears with provider, model and capabilities when configured; is absent
  when nothing is configured, without GOAT tools and when unlisted; the Antigravity line appears for
  Antigravity only; capabilities no route has are not claimed; both lines stay under a byte cap.
- goat2-host-mcp `media_gen`: a stored key names its route, and switching that provider off removes it (CLI checks off).
- goat2-host `tests/session_instructions.rs`: a real host with an injected port gives a Codex session the line without the
  Antigravity wording and an Antigravity session both; with no port or no route neither appears.
- goat2-host-core `every_section_fits_one_codex_instruction_entry` and the antigravity budget profile include the lines.

### Checks
`cargo test` and `cargo clippy --all-targets -- -D warnings` on goat2-host-media-gen, goat2-host-ports, goat2-host-mcp,
goat2-host-mcp-catalog, goat2-host-core; `cargo test -p goat2-host --test session_instructions --test mcp_schedule`;
`cargo fmt --all --check`; `node scripts/mcp-catalog-codegen.ts --check`; `pnpm check:ratchets`; `pnpm check:parity`;
`node scripts/check-discipline.ts origin/goat2 HEAD`; `python3 scripts/check-layers.py --manifests`.

## Decisions
- Common paths stay static; only the instruction lines depend on configuration.
- The Antigravity line appears only when a GOAT image route is ready, so it never points at an unusable tool.
- Plan audit round 1 (independent Opus 5.6 high): REQUEST_CHANGES, 0 P0, 2 P1, 6 P2. P1-1 (the planned "last known
  sign-in state" is wrong after a hang): that fallback is removed. P1-2 (host tests would start real CLIs): the check is now
  a `HostOptions` port. All P2 items are taken except `spawn_blocking` for the key and preference reads: the same small reads
  already run this way for goat_describe, and here they run in their own task.
- Plan audit round 2: APPROVE, 0 P0, 0 P1, 3 P2, all taken. The facade installs the port only with a real engine, a check that
  panics leaves the rule out and the session starts, and a hung CLI beside a signed-in one has a test.
- goat2-host-mcp gains a dev-dependency on the internal goat2-host-store, for a real `AssetService` in the readiness test.
- Code review round 1 (independent Opus 5.6 high, on `4be8730bd1`): APPROVE, 0 P0, 0 P1, 5 P2. Taken: the
  install is one tested function (real engine only), a failed check is logged, the artifact text got "worth revising" back,
  and the Plan mode condition is gone because a session's instructions stay when it leaves Plan mode while `media.*` already refuses
  there with a reason. Start delay measured on one Linux host with `codex` and `agy` installed: 329 ms for a cold check, 0 ms from the
  cache, beside the skill and memory work. `grok` was not installed there.

## Result
Rendered lines of an Antigravity session with an OpenAI key and a signed-in Codex CLI:

```text
- Images, when asked: `media.generate_image`/`media.edit_image` via openai:gpt-image-2.6-sunburst (also codex_cli); keep `provider` auto for `transparentBackground`, `referenceImages` (i2i), `outputPath` (workspace).
- Antigravity: prefer these to the `image-generator` subagent (JPG only) for transparent PNGs, reference-image edits or saving to a workspace path.
```

| Measure | Before | After | Limit |
|---|---|---|---|
| prompt-budget ratchet (B) | 15,099 | 15,124 | 15,129 |
| codex profile, no image route (B) | 5,167 | 5,167 | |
| antigravity profile, one image route from now on (B) | 5,375 | 5,723 | |
| bot profile (B) | 4,940 | 4,943 | |
| host-core-src-lines | 87,190 | 87,232 | 88,000 |

The unchanged codex profile shows that merging the literals did not change its text. Three rarely rendered variants do
change wording without losing a rule: a surface that lists only `thread.start` says "same-provider foreground work without model
options", a bot without `provider.list` says "check selection", and bots read "late or prefixed". The artifact section's retry clause
reads "(same one on retry)".

### Update after merging `goat2` with #7280, #7286 and #7289
- #7286 stopped the Core `tools/list` from checking the providers, because `agy` gives up on a slow listing. That stays as
  merged: Common paths are static text and need no check. The plan above still says `tools/list` awaits the same check. That
  now holds only for the Full listing, so on the default listing the check at session start is no longer work the session
  did anyway. It ends before the engine process starts, outside the window in which `agy` loads its tools.
- #7289 added `PINNED_OPTIONALS`, which names the arguments a common path shows. The two image paths use it, so the property
  reorder of `catalog/media.json` planned above is gone and that file is unchanged.
- #7280's artifact text is taken as it is, in place of the shorter retry clause described above. The room for it came from
  merging the path names of the child work rule, with the rendered text unchanged.
- Checked on the tree merged with `df21f5ff99`: goat2-host-ports 651, goat2-host-media-gen 85, goat2-host-mcp-catalog 36,
  goat2-host-mcp 398 (private `/tmp`), goat2-host-core 728 (2 ignored), goat2-host lib 60 (2 ignored), `session_instructions` 10,
  `mcp_schedule` 12, `artifacts_mcp`, `memory_injection`, and #7286's `antigravity_idle_resume` 10: pass. Prompt budget 15,124 of
  15,129 B, Common paths 1,417 of 1,500 units.
- NOT RUN: an independent review of the merge resolution.

## Active Branches/SHAs
| Branch | Scope | Tip |
|---|---|---|
| `goat/5bbf3166` | this change | see the pull request |

## Verification Proofs
Red first: 7 tests failed on the unwired code (2 Common paths, 1 readiness, 4 rule text), then the host test failed at the
missing `- Images` line before `permit.rs` was wired. After the change:

- `cargo test` goat2-host-media-gen 85, goat2-host-ports 642, goat2-host-core 728 (2 ignored), goat2-host lib 60 (2 ignored),
  `session_instructions` 10, `mcp_schedule` 12, `artifacts_mcp` and `memory_injection`: pass.
- goat2-host-mcp: 387 pass with an empty private `/tmp`. Three existing tests use `/tmp/x` as a path that does not exist and fail on a
  machine where another job left that file; they failed the same way before this change.
- Static checks on `ac26aa099e`: `cargo clippy --locked --all-targets -- -D warnings` on goat2-host-media-gen, goat2-host-ports,
  goat2-host-mcp, goat2-host-mcp-catalog, goat2-host-core and goat2-host, `cargo fmt --all --check`, `pnpm check:ratchets`,
  `pnpm check:parity`, `mcp-catalog-codegen.ts --check`, `check-layers.py --manifests` and `check-discipline.ts` (0 findings): pass.
- Code review round 2 on `ac26aa099e`: APPROVE, 0 P0, 0 P1, 1 P2 (record the static checks here). Later commits change only this file.
- A one-off run of the real check on that host named the signed-in `antigravity_cli` route, without transparency.

NOT RUN: a live Antigravity model turn that picks the tool, a paid image generation, `cargo test --workspace`, the other goat2-host
integration tests, macOS and Windows.

## Open Gaps
- `sign_in_environment_writes_make_older_probes_stale` (goat2-host-core) can hang. It hung in one full run and in 1 of 40 runs by
  itself, and passed in the two full runs after that. Inferred from the code: it sends one release signal, so a second settings
  save that parks at the same time waits forever. This change touches neither the test nor the provider settings code. Not
  reproduced on plain `goat2`.
- Three goat2-host-mcp tests depend on `/tmp/x` being absent (`outbound_upload_guard`, `slack_tiers`). Not changed here.
