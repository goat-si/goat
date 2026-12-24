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

## Plan (class C3, input guards are touched, so C4 review rules)
Rule for every step: an unattested, locked, secure, curtained or denied frame is never accepted. Only read-only reads are added.

1. **Reread.** `observe`, `assert`, `waitStable`, `openUrl` and `clipboard` read again when the only fault of a frame is that it is not attested, or that its tree could not be read (no lock, secure, password, pause or denied-app finding). A device that was attested before gets one foreground refresh (`probe_foreground`) and one more read, and further reads up to three only within 3 s. The next frame passes every check again. Home still decides on its first frame.
2. **Cause.** The refusal keeps its code and gains a fixed token (`detail`) and sentence: field of a wrong type (with the field name), conflicting flags, foreground app missing, foreground app differs from the refresh, system layer not read (S1), tree timed out, tree cut short, window changing, lock state unknown, or no reason given. No text from the screen and no app names.
3. **Taint.** No new way to clear one: only an accepted observation clears it, and `observe` now recovers by step 1. `releaseHid` stays allowed and says that the session is still tainted. The next step names `observe`, then `releaseHid`, then restarting the simulator.
4. **Home.** Skips only the comparison with the last seen app. The live app is still screened and the press is bound to it. When the sidecar answers `foreground_changed` with nothing sent, one more live check and press follow.
5. **Type.** `not_editable` before anything is sent, for roles that never take text (image, switch, slider, tab, bar, heading, and static text with no editable field over its centre). Buttons pass, because Safari's address button is typed into. `text_view` needs evidence from a real chat bubble (S4).
6. **Korean text on a Simulator.** With the keyboard closed: focus the field, observe, find the same field, fill it at its new place. Without exactly one match, stop and ask for a new observation. Mitigates S5.
7. **Pictures.** Code cells attach the images of `device.screenshot` like screen cells do. A batch step whose picture is not carried says so and names no `imageRef`.
8. **Open in dialog.** Not fixable here (S1, S2). Document it, and name it through step 2.

## Verification
Red-first tests in `goat2-phone`, `goat2-host-screen` and `goat2-host-mcp`. Negative cases: password, lock, pause, denied app, malformed fields, never attested, Home from a denied app. Clippy, rustfmt, `check-ratchets`, parity.
