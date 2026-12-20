import { Keyboard } from "react-native";
import { KeyboardController } from "react-native-keyboard-controller";

/**
 * Reads whether the Android IME is currently visible.
 *
 * React Native's legacy `Keyboard.isVisible()` can stay stuck at `true` after programmatic
 * `KeyboardController.dismiss()` or foldable layout changes miss `keyboardDidHide`, causing
 * hardware Back handlers to swallow every press forever. Prefer `KeyboardController.isVisible()`
 * (backed by live `WindowInsetsCompat.Type.ime()`) whenever available, falling back to
 * `Keyboard.isVisible()` only if the native controller is unavailable.
 */
export function isAndroidKeyboardVisible(): boolean {
  return typeof KeyboardController?.isVisible === "function"
    ? KeyboardController.isVisible()
    : Keyboard.isVisible();
}

/** Dismisses the Android IME via KeyboardController when available, else React Native Keyboard. */
export function dismissAndroidKeyboard(): void {
  if (typeof KeyboardController?.dismiss === "function") {
    void KeyboardController.dismiss();
  } else {
    Keyboard.dismiss();
  }
}

/** Dismisses the Android IME if it is currently visible and returns whether Back was consumed. */
export function dismissAndroidKeyboardIfVisible(): boolean {
  if (!isAndroidKeyboardVisible()) return false;
  dismissAndroidKeyboard();
  return true;
}
