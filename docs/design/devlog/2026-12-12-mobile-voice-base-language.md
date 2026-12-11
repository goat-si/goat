# Mobile iOS: base-language fallback for on-device voice transcription (ko-US -> ko)

## Problem

`apps/mobile/src/native/voiceTranscription.ios.ts` tried the device's preferred languages (`AppleLanguages`) and then
the app locale, each exactly as written. iOS pairs each language with the device region, so Korean on a US-region
phone is `ko-US`. The native prepare resolves a tag through the speech framework's equivalent-locale lookup, which
has no model for that pair and reports the locale unsupported. The loop then moved to the next language: a Korean
speaker got English transcription, or fell back to the environment.

## Change

Each candidate locale is followed by its base before the next language is tried: `ko-US` -> `ko`, and with a script
`zh-Hant-US` -> `zh-Hant` (never plain `zh`). The base is parsed from the string (Hermes has no `Intl.Locale`
before the polyfills load). Duplicates are dropped, so `en-US` adds `en` once. The first-locale availability check
and the stop-on-cancel or stop-on-model-failure rules are unchanged.

## Proof

- RED on origin/goat2: `pnpm --filter @goat/mobile exec vp test run src/native/voiceTranscription.ios.test.ts` fails with
  `expected 'en-US' to be 'ko-KR'` for `["ko-US", "zh-Hant-US", "en-US"]`. Three existing order tests also pin the
  old order (`gsw-CH`, then the next language); they now expect `gsw` between them.
- GREEN: that file with `src/native/voiceTranscription.test.ts`, `src/features/voice-input`,
  `src/features/settings/SettingsMicrophoneRouteScreen.test.tsx` and `src/hermesRuntimeSafety.test.ts`: 12 files,
  70 tests passed.

NOT RUN: on-device transcription on iOS 26 with a `ko-US` language setting (the simulator has no speech models; the
native resolution of a bare `ko` to the Korean model is read from the native module source, not observed).
