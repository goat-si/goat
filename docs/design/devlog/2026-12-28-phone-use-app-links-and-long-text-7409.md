# Phone Use: GOAT app links and long text on the iOS Simulator (#7409, part 1)

## Goal
An agent can pair the GOAT app on an iOS Simulator with Phone Use alone: `phone.openUrl` opens a pairing link, and `phone.type` enters a text of 237 characters.

## Baseline & Audit Evidence
`goat2` at `6fb06edf28`, pinned sidecar `v0.1.0-alpha.29`. Class C4 (a security policy changes).

Reported (#7409, iOS 27.0 Simulator): 24 and 30 characters are typed. With 38 or more the call ends `unknown_outcome` (`unknown_action_effect`) and the field is empty. A second `phone.type` replaces the first text. `phone.openUrl` with a page on 127.0.0.1 ends `url_handler_blocked`.

Links:
- L1, read in source. `UrlOpenPolicy` allowed `https` and `http` only, so a GOAT link was `blocked_url_scheme`.
- L2, measured on the pinned Linux binary (`serve --mock`, checksum equals the pin). It answers `resolve_url_handler` with `method_not_found`. `execute_sidecar_open_url` needs that answer, so every link through this sidecar was refused, web links too. Allowing the scheme alone would have changed the code of the refusal and nothing else.
- L3, same run. The sidecar refuses `javascript:` itself (`disallowed_url_scheme`). `goat2://` and `goat2-dev://` pass that check and stop at the mock's locked screen.
- L4, read in source. Registered schemes: `goat2`, `goat2-dev`, `goat2-native`, `goat2-native-dev` (iOS and Android) and `goat2-preview` (Android). `goat://` is not registered by any app here.

Long text:
- T1, read in source. `phone.type` on a field is one `Fill` to the sidecar. The 32-unit chunks of `chunked_typing` are for live input and never ran here.
- T2, read as machine code in the pinned binary. Printable ASCII is sent as keys, other text can be pasted. After the keys the driver reads the field. When it does not find the text and the text is printable ASCII, it runs a clean-up and answers Unknown.
- T3, not found. Which limit inside the driver ends the confirmation between 30 and 38 characters. The key helper sleeps 20 to 22 ms per key, more with shift, so a time limit is likely, but no such constant was identified. The resident bridge waits 15 s, which is not it.

## Decisions
1. **GOAT links are allowed (owner, #7409).** The list is fixed: the five schemes of L4. A test reads the iOS configs and the Gradle file and fails when they differ from the list.
2. **Shape.** `scheme://name`, where the name is a plain word without port or user, then URL characters only, at most 2048 bytes. Everything else is `invalid_url`.
3. **Handler.** A GOAT link goes to a GOAT app that registers its scheme, or nowhere. If the driver can name the handler, that answer decides. If it answers `method_not_found`, the host lists every app that could get this link (`PhoneDeviceTools::link_apps`): on a simulator from the `Info.plist` of each installed app, on Android over adb with `cmd package query-activities` for the exact link, because an app there can ask for one host or path only. One other app in that list, an empty list or an app that cannot be read means `url_handler_blocked`. So do a physical iPhone, where nobody can tell, and a `targetBundleId` outside the GOAT apps. All candidates pass the protected-app and policy checks.
4. **All older checks stay**: lease, taint, curtain, live unlocked and clear screen, foreground binding, cell time. Web links keep needing a driver that names the handler.
5. **The link stays out of receipts.** A pairing link lets a phone in, and a driver may repeat it whole or in part. The receipt of a GOAT link is written anew: method, scheme and plain codes. No text of the driver is kept.
6. **Long text is typed in pieces**, on an iOS Simulator and for printable ASCII above 30 characters only. The driver fills the first 24 characters, which replaces the old text. 24 is below the shortest failure and was measured to work.
7. **No piece without a look.** Before each further piece, and at the end, one text field has to show exactly the text so far. The app is fixed before the fill, and the field by the first look after it (kind and place from side to side). Two fields with the text, another field, another app or a reported focus elsewhere stop the call with `text_not_confirmed` or `foreground_changed`. White space that does not show at the end is reported as `delivered` with `screenVerified: false`. A piece without an answer taints the session.
8. **Time.** The call needs 2 s and 1 s per further piece, or it is refused before the first key.

## Known limits
- The list of apps is read just before the link is sent. An app installed in between is not seen.
- On Android the link is an argument of a short `adb` command on the host. It is not logged.
- The driver reports no focus today. If the focus moves to another field of the same app while the first one still shows the text, one piece of up to 24 characters goes there before the next look stops the call.
- iOS may ask "Open in ...?" first. The driver cannot read that dialog in every case (`system_layer_unread`, see the Build 31 entry).
- Android phones paired through the companion app refuse a GOAT link: `BridgeRpcDispatcher.resolveUrl` takes web addresses only.
- Autocorrection can change prose while it is typed. The call then stops with `text_not_confirmed`.

## Code review
Round 1 (independent, `gpt-6.1-terra`, xhigh, by reading, commit `a5022a76f7`): 3 P1, 3 P2, all fixed. P1: an installed GOAT app did not prove that it gets the link (now every app with the scheme counts), the field and the app were taken from the first look alone (now fixed as in decision 7), and only the exact address was taken out of receipts (now decision 5). P2: a long beginning passed for the text, the scheme table mixes iOS and Android (now the phone itself says who registers a scheme, the table only says who may), and white space at the end was ignored without a word.

Round 2 (same reviewer, commit `5af4315528`): no P0, 4 P1, 1 P2. Fixed after it, without a third round: the Android question named only `scheme://pair` (now the exact link), a receipt kept the driver's `snapshotId` (now dropped), and a piece could end in white space that a look does not show (now it ends before it, and only the last look accepts missing white space).

Two of the P1 are kept as known limits, against the reviewer's rating:
- **No proof of the focus.** The driver reports none, so the host cannot have it. It needs an app that moves the focus by itself while text comes in. The effect stays in the same app, is at most one piece, and the next look stops and reports it. The older live text path types all of a text without any look.
- **An app installed between the list and the open.** No order on the host closes this, only a driver that resolves and opens in one step. A driver that names the handler has the same gap for web links.

## iPad in a small window (#7409, part 2)
Not changed. `surface_metadata_invalid` is the host's answer to a frame that the driver does not attest or marks unreadable, and it keeps failing closed. The host computes no window positions for iOS: the driver moves elements to the screen (`locateWindow` in its Simulator bridge). So neither the refusals nor the tab bar that was reported 128 points too low could be shown to be a fault of `crates/goat2-phone`.

## Verification Proofs
Linux x86_64, rustc 1.95. `scripts/disk-preflight.sh`: 206 GB free, refused only for missing kache and OpenSSL headers, so only the changed crates were built.

Red first, tests on the old code: 3 of 5 `goat_links_tests` through the sidecar and 8 of 9 `long_text_tests` failed. The other three guard what already held (web links without a handler, no link in error texts, one fill for everything else).

The checks added after review round 2 for `snapshotId` and for pieces that end in white space also failed before their fix.

Green at `967ad20007`, each with `--locked`:

| Command | Result |
|---|---|
| `cargo test -p goat2-phone` | 400 passed |
| `cargo test -p goat2-host-device` | 558 passed, 1 ignored |
| `cargo test -p goat2-host-skills` | 168 passed, 1 ignored |
| `cargo test -p goat2-host-ports` | 775 passed |
| `cargo test -p goat2-host-screen --lib` | 1421 passed, 1 failed, 1 ignored |
| `cargo clippy --all-targets` for these five crates, `-D warnings` | clean |

The one failure is `a_real_headless_page_draws_webgl_and_webgl2`. It fails on the base commit on this machine too. `cargo fmt --check`, `pnpm check:ratchets`, `pnpm check:parity`, `scripts/check-discipline.ts` and `git diff --check` are clean.

NOT RUN: anything on an iOS Simulator, an iPad, a physical phone or an Android emulator. To repeat there: type a 237-character link, open a pairing link with `phone.openUrl`, and both again with the keyboard closed.
NOT RUN: the whole workspace, macOS and Windows builds, CI.
