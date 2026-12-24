# T3+ Track 2: Rust appearance engine

## Goal

A person can give a GOAT theme far more: up to 100 KB of CSS, a background picture of up to 16 MB, VS Code and Open VSX
themes, and their own arrangement of the sidebar rows. An agent can read a complete restyling guide. The 15 second
Keep or Revert review and Safe Mode work as before.

Class C4 (untrusted CSS, archives and images, persisted settings, tool contract). Base: goat2 at 5e107bed94.
The Web, Mobile and inline-mark lanes run in parallel. This lane does not touch their files,
except one type cast in apps/web/src/appearanceHostRecords.ts that the coordinator approved.

## Baseline & Audit Evidence

Inferred from reading code at 5e107bed94.

- The agent and person paths share one strict CSS sanitizer (crates/goat2-host-kit/src/appearance_sanitizer/). It
  accepts only /api/assets/ URLs and refuses data: and #id. The limit is 20,000 bytes.
- update_appearance replaces the whole customThemes list and cannot carry a layout.
- A client frame and a host frame are at most 8 MiB. An MCP answer is at most 32 KiB
  (crates/goat2-host-ports/src/mcp/outbound.rs:16).
- appearance.rs has 998 lines and the ratchet counts files over 1,000. goat2-host-core has 42 lines left.
- apps/web/src/vscodeThemeImport.ts and openVsxThemes.ts already convert themes in the browser. Their limits, ids and
  color math are the reference for the Rust port.
- The client selector allowlist names [data-user-message-bubble], which no web component renders.

Plan audit (Opus 5.6, high, 2026-12-24): 0 P0, 6 P1. All six were accepted before or while building:

| Finding | What was done |
|---|---|
| HttpGuard answers 403 to an img without an Origin, so the desktop window would show no picture | the picture path joins the guard's read list; tested through the running server |
| a person's layout change during a review stopped Revert and the deadline | the baseline and the review's applied state move together |
| a client that rebuilds its theme list, or an agent that sets the same theme again, dropped the picture | the host keeps the stored picture for the same id |
| cleanup could delete a picture whose metadata was not saved yet | one lock over file, metadata and cleanup |
| the old sanitizer refused every data: url | both checks follow one rule |
| a paired phone could send a layout next to a review answer | the phone policy refuses it |

Code review (Opus 5.6, high, 2026-12-24, at 3498222ab8): 0 P0, 0 P1, 3 P2. The three P2 and four of the five P3 were
fixed: brackets inside strings no longer hide a shadow length, a person above the size limit can remove themes one at a
time, and the guide says where a missing title goes. Round 2 (d33451591c, the web rules of decision 13): 0 P0, 0 P1, 4 P2,
4 P3. It found spellings that hid a length (!important in a string, an escaped quote, a call with no space after it) and
relative colors from transparent. All were fixed with tests, except the last one under Open Gaps.

## Decisions

1. **Shared contract.** The coordinator fixed the shapes all four lanes use. This lane published the full version (v2)
   on the shared board. The capability flag is host_status.themeStudio.
2. **Two CSS checks.** appearance/css_guard.rs is a CSS Syntax Level 3 tokenizer. It refuses @import, src(), image(),
   image-set(), cross-fade(), element(), every url() except data: and #id, and escapes in url and at-rule names or
   values. It runs on the CSS as sent and again on the exact text that is stored. The existing sanitizer still runs
   between the two, so CSS cannot hide or move controls. Stored CSS that did not change is not checked again, so an old
   theme never blocks a save. Nesting is limited to 32 levels and at-rules to 256, because later checks rescan them.
3. **Total CSS.** All custom themes together hold at most 3 MiB and the settings 6 MiB as JSON, so they fit one frame.
4. **Pictures.** The stored file name is random (bg_<32 hex>.<ext>), so a theme id never reaches a path. The type comes
   from the bytes, the size from the header, and at most 100 megapixels are accepted. The url carries the random key, so
   an <img> needs no token and a replaced picture gets a new url. The host owns fileName, mimeType and url; a client
   may set only opacity. At most 32 pictures are kept.
5. **Pictures and review.** The metadata is part of the theme record, so history and Revert carry it. A file is deleted
   only when the settings file does not mention its name anywhere, and never while that file is missing, unreadable or
   different from what the host holds. DELETE also removes it from the history.
6. **Person layout.** update_appearance.layout merges by key, only from the local UI, and opens no review. During an
   open agent review the same change goes into the baseline too, so it survives Keep and Revert.
7. **Row slots.** Items are a closed enum. title cannot be hidden, an item appears once, and spacer at most six times.
8. **Theme import.** The Rust converter gives the same colors as the web converter, checked against golden vectors made
   by it (scripts/theme-import-vectors.ts). One difference: where text would fall below 4.5:1, the surface or the ink
   gives way.
   A light and a dark theme of one family become one theme with variants. Import saves nothing.
9. **Open VSX.** Only https to open-vsx.org and its download host, with the checksum required. Limits as in the web
   client: 20 MiB package, 5,000 entries, 100 MiB unpacked, ratio 200, 256 KiB per file, 40 themes, include depth 8, and
   the same license list. Nothing is unpacked to disk.
10. **theme_read.** The answer gains guide. CSS over 6,000 bytes comes in pages (cssOffset): the main answer stays under
    the 32 KiB cap, a page under the 8 KiB one. theme_set no longer sends long CSS back.
11. **Selectors.** THEME_CSS_HOOKS is the documented list. A test fails when a listed selector is missing from the web
    source or refused by the sanitizer. The list equals the web list of #7254 (40 selectors).
12. **Size limits.** The typography types move from appearance.rs to theme_customization.rs. goat2-host-core gains one
    accessor of at most five lines.
13. **The same CSS as the web client.** The coordinator asked on 2026-12-24 that the host refuse what the web refuses
    (#7254). Borders go up to 4px. Text and icon colors must be visible, also inside color-mix() and var(). A variable
    may not stand for a length in border, outline, shadow, letter-spacing or line-height. The host also reads the
    fallback of var() and refuses a length in a custom property, which closes an older way around the shadow limit.
    See crates/goat2-host-kit/src/appearance_sanitizer/visible.rs.
14. **Tool listing.** appearance.theme_set must fit 4,000 bytes, so its schema points to the theme_read guide for the
    row items instead of listing them for each line. The guide also explains the marks of Track 1.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| feat/t3plus-track2-rust-appearance-engine | Track 2 (Rust) | everything above | PR #7270, code at dab342bd47 (2026-12-25) |

## Verification Proofs

At dab342bd47, merged with goat2 at 16b09f6fee (Track 1, #7281, included), on Linux:

- cargo test: 4,263 passed, 0 failed, 1 ignored

| Suite | Passed |
|---|---|
| goat2-contracts | 1,044 |
| goat2-client-core | 921 |
| goat2-host-mcp-catalog, goat2-host-ports, goat2-host-api | 729 |
| goat2-host-ws | 715 |
| goat2-host-kit (lib) | 443 |
| goat2-host-assets (lib) | 358 |
| goat2-host: theme_studio, admission, ws_host | 44 |
| goat2-host-mcp-dispatch (appearance) | 9 |

- cargo clippy --workspace --all-targets -- -D warnings, and cargo fmt --all --check: clean
- pnpm -r typecheck: pass. Web appearance and theme CSS tests: 382 passed
- check:ratchets, check:parity, check:frontend, check:regex-linear, check-layers and check-discipline: pass
- tests/theme_studio.rs saves a theme with marks, also inside one mode, through the running host. Its picture stays

NOT RUN: ci:* jobs, the rest of the workspace tests, a real browser against this host, a live download from open-vsx.org
(tests use a local registry), macOS and Windows.

## Open Gaps

- The web still refuses some CSS the host accepts: selectors without a documented hook, data: urls that are not images,
  other custom properties than the --app-theme colors, words that are no color, and backslashes in selectors. A theme
  that uses them is saved, and the web shows its notice instead of the CSS.
- On both sides a transparent role such as --app-theme-border can still be used as a text color through var().
- Revert drops a picture uploaded during a review, while a layout change survives. Not yet said in the guide.
- An agent cannot upload a picture. The guide tells it to ask the person, or to use a small data: image.
- The main theme_read answer does not fit the 8 KiB cap of Antigravity. Those callers get GOAT's usual cut answer with
  the whole result saved in a file.
- An older host that writes the settings drops the picture metadata of every theme, because its theme record has no room
  for unknown fields. The next start of this build then deletes the files.
- A theme with only a dark or only a light side stays one-sided. Only two themes of one family become one with both.
