# Dictation shortcut (#8169)

## Goal
On Windows the dictation shortcut works, a person can choose another one in Settings › Voice, and it starts
dictation while Korean, Japanese or Chinese text is being composed.

## Baseline & Audit Evidence
Baseline `c51068e496c`, 2027-01-01.

- Reported (#8169, Electron 45.7.0 on Windows): Alt+Space opens the window menu. The page gets no Space keydown in
  normal typing, and one with `isComposing` while Hangul is composed.
- Observed: `apps/web/src/composer/ComposerVoiceControl.tsx:52` fixed the shortcut to Alt+Space and line 365 ignored every
  composing keydown.
- Reported (electron/electron#49956): Electron cannot deliver Alt+Space as a keydown and keep the system menu. Closed as
  not planned.
- Observed: Shift+Cmd/Ctrl+Y is free in the default keybindings (`packages/goat2-client/runtime/shared/keybindings.ts:62`), the
  pane keys (`apps/web/src/mux/muxShortcuts.ts:22`) and the desktop menu. No Microsoft IME documentation found lists it.

## Decisions
- Ctrl+Shift+Y is the default off macOS. macOS keeps Option+Space. The old shortcut was never saved, so existing
  Windows and Linux users move to the new default without a migration.
- The shortcut and its mode live with the other dictation preferences in this device's storage. A default differs by
  platform and a held key needs its key-up, which the shared keybinding rules do not carry.
- Settings refuses keys that would type, system and editing keys, bare F5 to F12 (browsers and Japanese input) and keys
  another GOAT command uses in the composer. Alt+Space off macOS is one of them, so the Electron main process is unchanged.
- One composer records at a time. Starting in another one, also with its microphone button, ends the first recording. It is
  transcribed right away, or kept until asked for when automatic transcription is off. When no key is held, the next press stops it from anywhere in the window, because starting from the
  microphone button or moving to another composer takes the focus away. Escape drops one recording at a time.
- AltGr writes text on Windows and Linux, and so does Option with a letter on macOS. Neither starts dictation nor can be
  recorded. Option+Space stays the macOS default.
- When an IME hides the key, its letter comes from the active keyboard layout, so QWERTZ and QWERTY agree.
- Starting while text is composed first commits it, so the transcript lands after it.
- The iOS and Android apps have no hardware-key dictation shortcut, so there is nothing to mirror there.

## Review
An independent review of `30d08741f65` found that a toggled recording could not be stopped after the focus moved, that
typed characters and several fixed app keys were accepted, and that the layout was ignored while composing. Each got a
test that failed first, then the fix. A second round on `1ab0c1e6fda` found two recordings after a click on the
microphone button of another composer, and that Cmd or Ctrl with period, the emergency stop, was accepted. A third
round on `0f29c9f9c93` found that a press could be lost during that handover, that Escape dropped a recording waiting in
another composer, and that a mode change could leave a recording the keys did not stop. The last
round on `809d9329b26` found no blocker and one transcript that took the focus back. All were fixed the same way.

## Verification Proofs
Commands and results for the final head are in the pull request. Nine unit cases failed on the baseline. The Chromium
case composes a syllable through the browser's IME input and fails when composing keydowns are ignored again.

NOT RUN: a physical Windows keyboard with the Microsoft IME, and packaged Electron.

## Open Gaps
- Confirm Ctrl+Shift+Y on Windows with the Korean Microsoft IME, also where Ctrl+Shift switches the input language.
- Global hotkeys of other apps were not surveyed. A person can choose another shortcut when one collides.
