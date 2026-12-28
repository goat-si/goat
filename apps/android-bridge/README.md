# GOAT Bridge for Android

A separate Android app (`ai.trygoat.bridge`) that lets the computer a person paired read the screen, act on it, and list and
answer notifications. It shares no code with `apps/mobile-android`. The person can pause or revoke access on the phone at any
time.

## Build and test

```sh
cd apps/android-bridge
./gradlew :app:testDebugUnitTest
./gradlew :app:assembleDebug   # app/build/outputs/apk/debug/app-debug.apk
```

The tests write pictures of the screens to `app/build/previews`. No CI job builds this project yet.

## Protocol

`goat2-android-bridge/v1` carries one JSON object per WebSocket text message. The phone dials the address in the pairing code,
and after that the host sends requests. The files in `fixtures/goat2-android-bridge-v1` list every operation, event, error code
and limit, and one handshake with its proofs. `WireFixtureTest` runs them through the app.

- Pairing code: `goat2-bridge://pair?v=1&endpoint=<url>&token=<token>`. The address has to be `wss`. Debug builds also take
  `ws://127.0.0.1` for a USB port forward.
- Every dial has a new nonce. Phone and host prove that they know the token, which is never sent.
- An answer of 401 ends dialing until the person pairs again.
- The app has no Pen library yet. `BridgeTransport` is the interface a Pen 2 adapter implements, with the service `goat2`.
- A pass over the screen has a deadline: 5 seconds for windows with their elements, 4 for the windows alone, 1.5 for one element and
  for health. All passes of a touch or a picture together get 10 seconds. An app that does not answer, or answers late, gives
  `deadline_exceeded`, never a part of the screen. No touch and no text went out then, so the host may retry. When typing had already
  begun, the answer is `input_failed` and the host has to look first.
- The title of a window is never sent. A window whose owner Android does not name gives no elements at all.
- `swipe` takes an optional `holdMs` (3 seconds at most): the finger rests at the start for that time and then drags. A pause, a
  revoke or a lost connection takes the finger away, during the hold as well as during the move.
- `resolve_url` and `open_app` also take links of the GOAT apps (`goat2`, `goat2-dev`, `goat2-native`, `goat2-native-dev`,
  `goat2-preview`). The answer has `packageNames` with every app that takes the link, and in `packageName` the one to open. When
  any other app registered the scheme too, the answer is `app_not_found`. The link is never logged or repeated.
- `notifications_list` gives each notification its plain buttons in `actions`, each with an `actionKey`. `notification_action`
  takes that key. A key works once, for this connection and for exactly this content, and a pause ends it. Status `ambiguous` means that
  the app did not react, so nobody knows whether it did it. A button that may have been pressed is not offered again until the app
  posts the notification again. No host sends this operation yet (`fixtures/goat2-android-bridge-v1/notification-actions.json`).
- `health`, `control_state` and the pause events carry `pauseEpoch`, which grows with every pause and revoke. A request that acts may name
  the one it was made under. One from before a pause answers `stale_snapshot`, also after the person resumed.
- When the app in front does not answer, `health` still does and says so in `screenError`.
- A refusal for a missing service carries `disconnectReason`, in the words of `health`.
- `health` says whether the phone can take screenshots (`screenshotSupported`) and whether the person covered the screen
  (`screenCovered`).

## Files

- Phone to computer: the person shares files with GOAT Bridge and agrees on its screen. They wait in the private folder of the app,
  16 MB a file, 50 files and 200 MB at most. The computer lists, reads and removes them by id. A revoke or another pairing deletes
  them.
- Computer to phone: the file arrives in parts and waits in the private folder until its size and SHA-256 are right. Then it is
  saved to `Download/GOAT`. A pause, a revoke or a lost connection drops an unfinished file.

## When the computer stops

Five minutes after the last operation of a computer that touched the screen, the phone goes back to its home screen, so that nothing the
computer opened stays on the display. A black cover hides the way there. It goes away once the default home screen was seen in front twice
in a row, with nothing above it but thin system bars and the bar of this app. If that does not happen within 8 seconds, or the display
never confirms the cover, the cover stays, also after a restart of the service, until the person taps Show screen or Pause. While the
phone is on its way, the computer gets `busy`.

Any touch of the person, a pause, this app in front or a lost connection ends the countdown. A touch counts until the home key is pressed.
A phone that is locked or dark waits.

## What the person can turn on

- Black screen (Android 13 and later): the display is black for people nearby, and the computer goes on below it. Only the person
  ends it, with Show screen on the bar or with a pause. The connection, a revoke or this app in front do not end it.
- Pause with volume down: while the computer is connected, one press pauses it. The key never resumes.

## What a host cannot do

- See or fill password fields. Only `type` with `vaultSecret` may write into one.
- See or use banking, payment, password and sign-in apps, Google account prompts, Android settings and app stores, unless the person allows one on the
  phone. The person can protect any other app too. This app, permission screens and the notification shade are always closed to it.
- Touch the control bar. The bar moves out of the way, and a swipe that would cross it at both edges is refused.
- Lift a pause that the person made on the phone.
- Read one time codes, card numbers or text typed from the vault. They are replaced in text and painted over in pictures.

## Known limits

- Before Android 14 an app cannot ask whether a window is protected against capture. There the list of protected apps and a check
  for black pictures decide, and text of a protected window of an unlisted app stays readable.
- Android 10 has no screenshots for accessibility services. The answer is `screenshot_unsupported`, and reading the elements works.
- Below the black screen Android 13 allows no picture (`screen_covered`). Android 14 and later put it together from the windows of
  the apps and the keyboard, so bars of the system are black in it. An app whose picture does not have the size of its window
  refuses the whole picture.
- The black screen takes no touches, so that the computer can work. A touch by the person reaches the app below it.
- Pictures of other apps in the list of recent apps are not covered, unless those apps protect themselves.
- A host can paste the clipboard into a field, through the menu that Android shows there. That can include a password field.
- A pause takes a touch back that is under way. This relies on how Android 10 to 15 treat a gesture that continues an unknown
  stroke, and was not tried on phones of every maker. Where it does not work, the touch runs to its end, three seconds at most and
  six with a hold.
  The part that already happened stays, so the answer is `gesture_failed` and the host has to observe again.
- When a connection drops without a pause, a swipe that already started runs to its end. One with a hold is taken back.
- A call that another app does not answer keeps its thread until Android gives up on it. Four threads at most wait like that.
- The countdown to the home screen sees touches, not keys: a person who only types on a hardware keyboard for five minutes is sent home.
- Android does not tell a service about windows that take no touches. Such a window of another app above the home screen is not noticed.
- Before Android 12 an app cannot ask whether a button of a notification opens a screen, so no buttons are offered there. Later the filter
  removes buttons that open one directly. An app can still open a screen of its own after another button.
- When 500 pressed buttons still belong to notifications that are there, no further one is pressed.
- Android 15 and later replace the text of notifications they consider sensitive before any app sees them. Such a notification takes
  a reply only when the app names the chat in another way.
- Vault text is remembered in memory only, so it is no longer hidden after the app process restarts.
