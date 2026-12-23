# iOS Build 29 L1: App Store compliance and the GOAT2 name

## Goal

Close P0-2, P0-4, P1-1, P1-2, P2-1, P2-3 and P2-6 of the store compliance audit and give the review app its name, GOAT2. Branch
`goat2_ios_b29_l1_store_compliance`, based on `pr/ios-native-tf28-build28` at `bba27b6504`. `Localizable.xcstrings` belongs to
lane L2 and is unchanged.

## What changed

- **Privacy manifest.** `Resources/PrivacyInfo.xcprivacy` declares no tracking, four API categories with five reasons, and the five
  data types of the account. GOAT2Native and GOAT2ProductionCutover copy it to the root of the app. The brief had three
  categories. Disk space (E174.1) was added after review, because the Rust core calls statfs and
  fstatfs in SQLite, and fstatfs and fstatvfs in rustix.
  E174.1 is the closest reason that Apple offers: SQLite mostly asks for the type of the file system, not for free space.
- **Beta link.** The About page has no "Check beta builds" row. Only the production app ever showed it, so the row and its link
  code are gone instead of hidden.
- **Legal links.** Legal, privacy, terms and security open on trygoat.ai. The old addresses are no longer allowed in the page.
- **Account card.** The signed-in card has "Delete account", which opens trygoat.ai/account/delete/. If the page does not open, the
  card says so and shows the address. The button always shows, because the card does not know whether a computer is paired.
- **Sign in with Apple.** Both buttons are drawn by the same code. Apple is first, so the text about the browser stays under Google.
  The title is "Sign in". It and "Delete account" use keys that the catalog already has in nine languages.
- **Name.** The display name and bundle name of the two shipping apps are GOAT2, and so are the permission texts and the About title.
  The Dev apps keep their display names. All apps share one Info.plist, so the bundle name of a Dev app is now its display name.
  The microphone text also names live voice calls, and speech recognition has a text.
- **Bonjour.** `NSBonjourServices` is gone. Nothing in the app, its extensions or `goat2-client-core` browses for services.

## Verification

Run on macbookpro2.

- Failing first: the new and changed tests ran against the old sources, with 39 issues in Swift Testing and 2 XCTest failures. The test
  of the deletion button uses a new function and has no failing run.
- `swift build --build-tests -Xswiftc -warnings-as-errors`: exit 0, 0 warnings.
- `swift test`: 6419 XCTest tests with 88 skipped and 0 failures, and 878 Swift Testing tests passed.
- `Wave11ARemoteBrowserTests.testLoadFailureRetriesByItselfWhenTheMachineReturns` fails now and then. The base without this change
  fails it in 5 of 12 runs. The run above passed. It is not changed here.
- `xcodebuild` for a generic iOS device, Debug, unsigned, both shipping apps: exit 0. The built apps hold the manifest at the root, both
  names are GOAT2, and there is no Bonjour key.
- check-native-mobile-ratchets passes and check-discipline has 0 findings. The largest changed Swift production file is under 800 lines.
- Headless pictures of the pairing page in Light and Dark: signed out with and without Apple, signed in with and without computers.
- All five trygoat.ai pages answer 200.

NOT RUN: simulator, real phone, archive, App Store Connect validation, the privacy report of Xcode, CI.

## Open before submission

- The page trygoat.ai/account/delete/ tells people to delete the account in the app on a computer, or on a phone connected to one, and
  otherwise to write an email. Someone who only has the phone can therefore not finish the deletion there. Guideline 5.1.1(v)
  expects that they can start it themselves, so review may still object. It needs a web form or a call from the phone.
- The same page says that the record keeps the email address, display name and sign-in identifier with no automatic expiry. Apple
  expects the account and its personal data to be deleted, so the service needs a change too.
- The legal page in the app runs no JavaScript, and Cloudflare hides email addresses on trygoat.ai behind JavaScript. The page
  therefore shows "[email protected]" instead of the contact address. The browser button in its header opens
  the page with the address. Turning off email protection for the legal pages fixes it.
- The privacy policy also names push tokens, activity titles and usage events. The manifest has the five types of the brief. The
  privacy answers in App Store Connect should be checked against the policy.
- Widget, share, watch and notification extensions still say "GOAT 2" and have no manifest. The shipping apps do not embed them.
  Other texts in the app and in the catalog also still say "GOAT 2".

## Independent review

Round 1 on `c5d3436248` by claude-opus-5-6 at high effort: FAIL, 1 P1, 2 P2, 2 P3. The P1 is the disk space category, confirmed in a
debug build of the core library on this Mac and fixed with a test that failed first. The P2 findings are about the website and the
service and are listed above. The P3 findings were wording and are fixed. The strict build, the
full test run, the ratchets and check-discipline ran again after the fixes with the same results. The device builds did not.

Round 2 on `c0ea0cc866` by the same reviewer: PASS, 0 P0/P1/P2, 1 P3. The P3 was that fstatvfs comes from rustix and not from SQLite. The
comment and this file now say so. After that only the strict build and the seven tests of this suite ran again.
