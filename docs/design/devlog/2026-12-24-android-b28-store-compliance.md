# Android Beta .28, first slice: ready for Google Play as GOAT2

Branch `goat2_android_b28_l1_store_compliance`, based on `goat2_android_b27_perf_core_dedup_parity` at e307162ff1. No pull request: the Beta .28
integration takes the branch.

## Goal
The eight Android items of the store audit in the brief are done, and the app is called GOAT2. One of them, reporting an AI answer, is a first
step that needs a server (see Remaining Risks). The bot home sheet can be closed with a tap on Close.

## Baseline & Audit Evidence
- The audit "Store compliance, iOS and Android" is named in the brief. Its file was not on this machine, so the items come from the brief.
- Observed on e307162ff1 with the new tests: About named a Firebase App Distribution link, the sign-in card and the message menus had no way to
  delete an account or report an answer, and the names and certificates were the old ones.
- Reported by the 3D bot face lane from the emulator (Android 15, 1080x2400, 420 dpi): Close of the bot sheet lies at y 48 to 174 px, and
  the status bar takes every touch above 136 px. The test shows the same 48 to 174 px without the fix.
- Observed on 2026-12-23: `/legal/`, `/privacy-policy/`, `/terms-of-service/`, `/security-policy/` and `/account/delete/` on trygoat.ai answer 200.
  Without the last slash they redirect (308), so the app uses the slash.

## Decisions
- **No beta link in any flavor.** The row was only in the production app, so it is gone with its strings.
- **"Coming soon"** is gone with the flag `connectUnavailable`, which no code ever set to true.
- **Deleting an account without a computer**: on the sign-in card, and in Settings > Account. That page said that a computer is needed.
- **The name**: preview and production are GOAT2, About is "About GOAT2". `dev` and `devCutover` keep their names. Other texts with "GOAT 2" stay,
  because `DecisionNotices.kt` compares sentences that computers send.
- **Certificates**: `src/production/res/xml/network_security_config.xml` is the shared file without user certificates. A test keeps the two equal
  otherwise. Computers on the local network are still reached without TLS. Preview still trusts user certificates.
- **Reporting an AI answer** confirms first, says that nothing is sent automatically and opens the page with the contact address. The coordinator chose
  this for the first submission. There is no stub for a server that does not exist.
- **Demo launch**: building the production bundle or APK runs the check, so no workflow has to call it.
- **Bot sheet**: the padding is on the sheet and not on its content. The whole header moves, and a short sheet gets no empty space.

## Verification Proofs
- Red first: nine tests of the first commit were run on e307162ff1. Eight failed, each for its own fault. The ninth, about the About page, can only fail in the
  production app. The tests for Settings > Account and for a phone without a browser failed before their fixes too.
- Bot sheet at 420 dpi with a bar of 136 px: the touch areas of Close, Home and Library start at 48 px without the fix and at 184 px with it, at full height.
- Full `:app:testPreviewDebugUnitTest` on JDK 17 with stub bindings at bceb37d179: 4,817 unit and 678 Compose tests, 0 failed, 14 skipped.
- `:app:testProductionDebugUnitTest` at bceb37d179 for the store and system settings tests: 22 tests, 0 failed. It reads the label and the certificates of the
  production app.
- `:app:bundleProductionRelease` and `:app:assembleProductionRelease` at bceb37d179, unsigned, without push and with stub bindings: both demo launch
  checks ran by themselves and passed. A bundle with the demo text added to its code was refused.
- Read from that bundle: the label is GOAT2, no certificate entry for "user", and none of "appdistribution.firebase", "Check beta builds", "Coming soon" and
  "goat-si.github.io" in code or resources.
- `check-native-mobile-ratchets.ts --android`: 0 / 0 / 0. `check-discipline.ts`: 0 findings. The largest changed main Kotlin file has 720 lines.
- Independent review (claude-opus-5-6, high, reading only). Round 1 of 1fa52480cd: FAIL, one P1 (the report leaves the app), two P2, five P3. Round 2 of
  dedeb57e9e: PASS on code, no P0, P1 or P2, six P3. The P1 stays open as a policy risk, see below. bceb37d179 fixes the crash that round 2 found, and no reviewer
  has read it.
- NOT RUN: a device or emulator (the taps on the bot sheet are left to the central check), the app with the real bindings, a signed build, a build
  with push, screenshots, and CI. `scripts/disk-preflight.sh` refuses this machine because its Rust cache tool is missing. No Rust was built, and
  about 190 GB were free.

## Remaining Risks & Next Steps
- **Open, owner and server: an endpoint for reports of AI answers.** Google's AI-Generated Content policy asks for a report without leaving
  the app. The link leaves it, so Google Play can still reject the app for this. With an endpoint, the dialog becomes a form with a reason, optional text of the
  answer and consent.
- **Open, web: the email address on the legal pages.** Cloudflare hides it unless JavaScript runs, and the legal page inside the app has JavaScript
  off. It shows "[email protected]" there. "Open in browser" shows the address.
- With a paired computer that is offline, Settings > Account shows no deletion link while the status of the account is unknown. The sign-in card has it.
- The deletion page starts with the steps for a paired computer. A person without one has to use its email way further down.
- Two texts still say "GOAT Connect · Unavailable" with "for now" (`ConnectionEnvironmentRow.kt`, `SettingsSuiteModels.kt`). They show only for rare
  kinds of computers.
- The Korean app opens the English pages. `/ko/legal/` and `/ko/account/delete/` exist.
- Preview and production have the same name on a phone that has both.
