# P2-05: sandbox CSP, program sniffing, bearer redirects, keyframe credits, Aside paging

Base `bd6059e1644935f19c141d704427ff8933035146`. Roadmap item: `docs/prd/2026-12-25-roadmap/P2.md` P2-05. No layout change and no wire schema change.
Two texts are new: the refusal for a disguised program, and Pi's notice when an external MCP server redirects.

## What changed

1. **Offline sandbox policies say `webrtc 'block'`.** The document viewer, artifact and live visual shells (web, hosted headers, dev server,
   desktop), the host's HTML and SVG asset headers, the shared Rust renderer and MCP app pages that declare no network domain. The app's own
   policy and the Live Voice pages are unchanged, and tests assert the app policy has no `webrtc` directive.
2. **The desktop file guard refuses programs and scripts by content.** `#!`, ELF, `MZ` and Mach-O (32, 64 bit, fat, both byte orders) answer
   `permission_denied` with detail `open_file_executable`, whatever the file is called.
   App bundles and files with the executable bit still launch, unless a program is named like a document or media file.
3. **Bearer requests do not follow redirects.** `goat2-host-engines` and `goat2-host-connectors` send no bearer from an HTTP client of their own. Two clients the
   engines start did follow redirects: the ACP MCP bridge (`goat2-acp-mcp-bridge`) and the Pi extension's `fetch` (`goat2-engine-sdk`), which also
   sends external servers' key headers. Requests now fail on a 3xx and notifications are not resent. A test in `goat2-host-engines` pins the quota transport it builds, which was already safe.
4. **The control media queue keeps credits for keyframes** (`control_media/credits.rs`). 8 frames and 12 MiB per viewer, 2 frames and their largest size
   kept for keyframes. A delta never replaces an unread keyframe. After a refused or skipped frame, deltas wait for the next keyframe.
5. **Aside `read_page` always advances or says it cannot.** Title and url are bounded before the text is fitted, `nextOffset` is never equal to
   `offset`, and an answer that cannot advance carries `zeroProgress: true`. Starting `aside mcp` for an open is bounded by the 6 s cold budget;
   waiting for a busy session and running the page script still use the caller's deadline.

## Decisions and limits

- **Chromium ignores `webrtc 'block'`.** Builds 159 and 160 log it as unrecognized. The directive only helps engines that support it. In Chromium the
  shells rely on their script lockdown, which this change does not extend. The new browser test checks the visual's own window only, and a raw
  `text/html` asset opened outside a shell has just the header. Closing WebRTC fully in Chromium is follow-up work.
- **An external MCP server that answers with a redirect stops working in Pi**, a same-origin one included. The notice now says to set the final URL.
- **8/2/12 MiB is an interpretation.** The roadmap gives the numbers without units. This reads them as 8 frames, 2 of them reserved, 12 MiB.
- **No producer sends delta frames today.** JPEG frames are all keyframes, so viewers behave as before. A codec with deltas must also ask its encoder for a
  keyframe after a refusal. Frames stop at 512 KiB, so the byte limit is tested with synthetic sizes.
- **Scripts no longer open in an editor through `launch_app` with a path**, unless they have the executable bit and no document name. Text that starts with `MZ` and Java
  class files are refused too.
- **Not in this change:** the native iOS and Android copies of the policy (they need device screenshots from the PR head), and the `direct_cdp` parts of P2-05.

## Audit and review

- Plan audit (Opus 5.6, high): 3 P1, 6 P2, 1 P3 group, all folded in before the code. The P1s were the Chromium finding, the Pi extension, and a queue rule
  that could have dropped a fresh keyframe.
- Code review of the first commit (Opus 5.6, high): 1 P1, 2 P2, 2 P3. The P1 was this file and a test comment claiming more WebRTC coverage in Chromium
  than there is; both are corrected. The P2s are fixed: the Pi notice names the redirect, and the executable bit no longer launches a program with a
  document name. The P3s are fixed too (wording here, and a bridge test server that now reads the whole request).
- Round 2 on the fixes and the merge with `goat2`: no blocker. It found this file missing from the commit and suggested more document names; both are done,
  and that last change (names and a test) had no further review.

## Verification

Linux x86_64. Each new test was run on the unchanged code first.

| Test | Before | After |
|---|---|---|
| `goat2-host-cua` `open_file_executable_tests` | 4 of 6 fail (the other 2 guard against over-blocking); the later document-name cases fail too | pass |
| `goat2-host-screen` `credits_tests` | 7 of 7 fail, 2 more added with the code | pass |
| `goat2-host-screen` `aside_progress_tests` | 4 of 4 fail (`nextOffset 0 did not pass 0`, open took 60 s) | pass |
| `goat2-acp-mcp-bridge` `tests/redirects.rs`, `goat2-engine-sdk` `tests/pi_extension_redirects.rs` | fail, redirect followed | pass |
| CSP: `goat2-client-rich`, `goat2-host-assets`, `@goat2/client`, `@goat2/shared`, desktop | fail | pass |
| `goat2-host-engines` `quota_redirects` | pass, records existing behavior | pass, and fails with the policy removed |
| Live visual shell in Chromium | pass, records the existing lockdown | pass |

Run after merging `goat2` (`aa43d2b51b` or later) into the branch:

- `cargo fmt --all --check`; `cargo clippy --all-targets -- -D warnings` for the eight touched crates: clean.
- `cargo test`: `goat2-host-cua` desktop 307, `goat2-host-screen` control media and engines 106 (1 ignored, needs a signed-in Aside),
  `goat2-host-ws` control media 3, `goat2-host-engines` ACP 27, `goat2-acp-mcp-bridge`, `goat2-client-rich` and `goat2-host-assets` in full, the two Pi
  extension suites: 0 failures. `goat2-client-ffi` rich tests passed before the merge.
- Typecheck of client, shared, desktop and web; ratchets (no cap changed), parity, regex, frontend, i18n, oxlint; web build and entry bundle: pass.
- CSP suites: client 6, shared 32, desktop 18, web unit 55, Chromium 51: 0 failures.

NOT RUN: workspace-wide clippy and tests, and the opt-in CI jobs (the lane brief asks for no `ci:*` label). They are due before merge.
NOT RUN: macOS and Windows. The guard's Windows launch route and the Mach-O cases ran only as byte tests on Linux.
NOT RUN: a real Aside, a packaged desktop app, and Safari or Firefox for the `webrtc` directive.
