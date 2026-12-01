// Shared IME composition event guard for GOAT 2 web & v1/seam keyboard handlers.
// Adapted from GOAT 1's `isComposingEvent` pattern (`apps/web/src/components/CommandPalette.escape.ts:9-13` @ 916b5ccc1b2).
//
// On macOS WebKit/Chromium/Electron CJK IMEs (Korean, Japanese, Chinese), pressing Enter, Escape,
// arrows, or shortcuts to confirm or cancel an active composition can emit a `keydown` event with
// `isComposing === false` while `keyCode === 229` (VK_PROCESSKEY). Checking both `isComposing`
// (on the event and React's `nativeEvent`) and `keyCode === 229` prevents premature submission,
// dialog dismissal, navigation, or shortcut activation.

export interface ImeKeyEventLike {
  readonly isComposing?: boolean | undefined;
  readonly keyCode?: number | undefined;
  readonly nativeEvent?: {
    readonly isComposing?: boolean | undefined;
    readonly keyCode?: number | undefined;
  } | undefined;
}

export function isImeComposingEvent(event: ImeKeyEventLike): boolean {
  return (
    event.isComposing === true ||
    event.nativeEvent?.isComposing === true ||
    event.keyCode === 229 ||
    event.nativeEvent?.keyCode === 229
  );
}
