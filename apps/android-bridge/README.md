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
- Android 10 has no screenshots for accessibility services.
- Pictures of other apps in the list of recent apps are not covered, unless those apps protect themselves.
- A host can paste the clipboard into a field, through the menu that Android shows there. That can include a password field.
- A pause takes a touch back that is under way. This relies on how Android 10 to 15 treat a gesture that continues an unknown
  stroke, and was not tried on phones of every maker. Where it does not work, the touch runs to its end, three seconds at most.
  The part that already happened stays, so the answer is `gesture_failed` and the host has to observe again.
- When a connection drops without a pause, a swipe that already started runs to its end.
- Android 15 and later replace the text of notifications they consider sensitive before any app sees them. Such a notification takes
  a reply only when the app names the chat in another way.
- Vault text is remembered in memory only, so it is no longer hidden after the app process restarts.
