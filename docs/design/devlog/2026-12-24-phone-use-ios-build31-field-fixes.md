# Phone Use: field fixes from iOS Build 31 QA

## Goal
An iOS Simulator session does not get stuck on a healthy screen. A read that fails says why. A tainted session always has a way out. `press("home")` works from any allowed app. A screenshot call returns its picture.

## Baseline & Audit Evidence
`goat2` at `cb92b7624e` (includes #7274), pinned sidecar `v0.1.0-alpha.29`.

Reported (Build 31 QA, iOS 27.0 Simulator): up to 7 refusals `surface_metadata_invalid` in a row, 3.5 to 11 s each, after a system alert, `simctl openurl` or the keyboard. `claimControl`, `openApp` of the same app and `observe` ended it.

Read in the published sidecar archive (checksum equals the pin). Its Simulator bridge source is embedded as text, the Rust parts were read as machine code:
- S1. While an app is in front, the bridge also reads SpringBoard for an alert. When that read fails, runs out of time or is cut short, it reports the whole frame `truncated` and adds `com.apple.springboard` to `allBundles`. Its own reason, `springboard_overlay_probe_incomplete`, was found only in the bridge, not in the daemon.
- S2. The alert is shown only when SpringBoard's tree has a visible alert, sheet or dialog with text, a labelled enabled button and an area. An alert drawn by another process that cannot be read counts as a cut-short read.
- S3. The Simulator driver has no `release_ax`. The only read-only refresh is `probe_foreground` and a new read.
- S4. No key named globe or input source exists. The driver treats `text_field`, `search_field`, `text_view`, `text_area` and `combo_box` as editable. No field that tells a read-only text view from an editable one was found in its answers.
- S5. When a paste shows no effect in Safari, or in any app when the field is not found again after the focus tap, the driver holds a point for 450 ms to open the Paste menu. That point was stored before the keyboard moved the field. Inferred: this can press the language key. Not observed.

Read in GOAT:
- G1. `crates/goat2-phone/src/adapter/state.rs`: `observe` reads an unattested frame again only while the daemon has never attested the device. A touch already reads once more (#7274).
- G2. `crates/goat2-phone/src/adapter/cold_start.rs`: a frame whose curtain is up only because the tree timed out is not read again.
- G3. `crates/goat2-phone/src/adapter/foreground.rs`: Home is refused `foreground_changed` although the new app was just screened. A fresh cached observation can also bind Home to the previous app.
- G4. `crates/goat2-host-mcp/src/mcp/code_run.rs`: `surface_to_outcome` drops the images of a call, so `device.screenshot` in a code cell returns sizes only. A direct call returns the image.
- G5. `crates/goat2-host-screen/src/screen/phone_engine_batch.rs`: every `observe` step names its `imageRef`, but a batch carries the last picture only. The other refs match nothing.

Seen later in the field report (element records from the same app):
- F1. A read-only chat bubble is listed as two `text_view` elements in one place: one has the text as `value` and no label, the other has it as `label` and no value. The composer is one `text_view` whose label is its name. No record has `focused`, traits or a placeholder.
- F2. Before the failed Korean input the keyboard was closed and the composer lay at the bottom of the screen (y 790). Afterwards the keyboard was open, the composer had moved up (y 432) and the language menu was showing. This fits S5.

## Plan audit
Independent audit (Opus 5.6, high) of the first plan: 1 P0, 8 P1, 5 P2. All P0 and P1 findings are in the plan below, except that step 6 was kept: F2 arrived after the audit, which had asked to hold it as inferred.

## Plan (class C3, input guards are touched, so C4 review rules)
Rule for every step: an unattested, locked, secure, curtained or denied frame is never accepted. Only read-only reads are added, and step 6 moves the driver's own focus tap to the host.

1. **Reread.** `observe`, and the check before `openUrl` and `clipboard`, read again when the only fault of a frame is that it is not attested, or that its tree could not be read. A device that was attested before gets one foreground refresh (`probe_foreground`) and one more read, and further reads up to three only within 3 s. A finding in the refresh stops this. Every read stays inside the cell's time. The check after a clipboard read never reads again, and compares the curtain once more. `waitStable` sees every unattested frame and restarts its window. Home still decides on its first frame.
2. **Cause.** The refusal keeps its code and gains a fixed token (`detail`) and sentence. A security finding comes first. No text from the screen and no app names.
3. **Taint.** Only an accepted observation clears a taint, and `observe` recovers by step 1. `releaseHid` works meanwhile and keeps the taint. The next step names the way out for virtual and physical phones.
4. **Home.** Skips only the comparison with the last seen app, single or in a batch. The live app is still screened and the press is bound to it. When the sidecar answers `foreground_changed` and says that nothing was sent, one more live check and press follow. A second change is refused.
5. **Type.** `not_editable` before anything is sent, on iOS: roles that never take text, buttons outside Safari, and the bubble pair of F1 while the keyboard is closed. A text field over the target's centre, or anything unclear, leaves it to the driver.
6. **Korean text on a Simulator.** With the keyboard closed: have the driver tap the field by its ref, observe, find the one field with the same role and name in the same app, and fill it at its new place. The place counts when the field moved and every key is listed below it, or when a second look finds it in the same place and no keyboard can be there. After four looks without that, stop with `field_not_ready` and report the tap as sent. The agent never sees these observations, so a ref without a snapshot no longer resolves against them, and the reply names the new ref as `typedInto`. When the driver refuses the tap unsent, or an input came after the observation, the old way decides.
7. **Pictures.** `device.screenshot` names a unique `imageRef`. A code cell attaches the pictures of its calls (6 at most) and names those left out, or lost by a resume. A batch step whose picture is not carried says `imageOmitted` and names no ref: such a ref matched nothing, while `screen.emitImage(obs)` outside a batch always worked.
8. **Open in dialog.** Not fixable here (S1, S2): the driver has to read the process that draws the dialog. It is documented in the phone-use skill, and step 2 names it `system_layer_unread`.

## Code review
Round 1 (independent, Opus 5.6, high, by reading): no P0, 3 P1, 7 P2, 4 P3. The three P1 were in step 6: a tap at a stored point without the driver's check of the ref, a top-level `snapshotId` that changed what plain refs mean, and text that could go to another app that came to the front. All P1 and P2 are fixed as described in step 6. Open P3: `waitFor` and `waitGone` do not name the surface cause yet, an input that iOS lists only as a button stays `not_editable` outside Safari, and a malformed app list is named `security_finding_reported`.

Round 2 (same kind, commit `668253e2d2`): PASS, 0 P0, 0 P1, 1 P2, 4 P3. The P2 (screen height taken from off-screen rows) and two P3 (a keyboard still sliding in, listed keys without a summary) are fixed after that review. These changes only make the check of the field's place stricter. Open P3: the tap can be sent with too little time left for the text, which then ends as an unknown outcome, and a look refused by policy is stored without the mark that the agent never saw it.

## Not proven here
- Step 1 is a read-only improvement. QA saw up to 7 refusals in a row, so one more read may be refused the same way. Only a Simulator run can show how often it recovers.
- Step 6 removes the stale place that S5 and F2 point to. It was tested against a scripted driver, not on a Simulator.
- The driver should also recompute the place it holds after the keyboard moved the field, and name its reason `springboard_overlay_probe_incomplete`. That is a change in the sidecar.

## Verification
Linux x86_64, rustc 1.95. `scripts/disk-preflight.sh` refused only for missing kache and OpenSSL (more than 200 GB free), so only the changed crates were built.

- Red first: the new tests on the code of `cb92b7624e` failed 10 of 11 in `goat2-phone` (`build31_tests`), 6 of 7 in `goat2-host-screen` (`build31_tests`) and 2 of 2 in `goat2-host-mcp` (`code_mode`). The two that passed guard what already held: clipboard text stays withheld, and Safari's address button takes text. The tests added after review round 1 were not run on the old code.
- `cargo test -p goat2-phone --lib`: 350 passed. `cargo test -p goat2-host-screen --lib phone`: 210 passed. `goat2-host-mcp`: 387, 36 catalog, `goat2-host-mcp-dispatch`: 724 and 1 ignored, `goat2-host-skills`: 109, all passed.
- All of `goat2-host-screen --lib` (before the last change to the field check): 1139 passed, 1 failed. `direct_cdp::ops_wait::function::tests::a_function_wait_is_read_only_bounded_and_masked` needs a real browser and fails the same way on `cb92b7624e` on this machine.
- `cargo clippy --all-targets -- -D warnings` on the five changed crates, `cargo fmt --check`, `scripts/check-ratchets.ts` (no limit changed) and `pnpm check:parity`: clean.

NOT RUN: anything on an iOS Simulator, a physical phone or Android. The report's own steps still have to be repeated there: a system alert, `openurl` and the keyboard before `observe`, Korean text with the keyboard closed, and Home from another app.
NOT RUN: the whole workspace, macOS and Windows builds, CI.
