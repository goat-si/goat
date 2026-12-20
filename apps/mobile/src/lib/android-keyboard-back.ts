import { Keyboard } from "react-native";
import { KeyboardController } from "react-native-keyboard-controller";

/**
 * Dismisses the Android IME if it is currently visible and returns whether Back was consumed.
 *
 * React Native's legacy `Keyboard.isVisible()` can stay stuck at `true` after programmatic
 * `KeyboardController.dismiss()` or foldable layout changes miss `keyboardDidHide`, causing
 * hardware Back handlers to swallow every press forever. Prefer `KeyboardController.isVisible()`
 * (backed by live `WindowInsetsCompat.Type.ime()`) whenever available, falling back to
 * `Keyboard.isVisible()` only if the native controller is unavailable.
 */
export function dismissAndroidKeyboardIfVisible(): boolean {
  const hasController = typeof KeyboardController?.isVisible === "function";
  const visible = hasController ? KeyboardController.isVisible() : Keyboard.isVisible();
  if (!visible) return false;
  if (typeof KeyboardController?.dismiss === "function") {
    void KeyboardController.dismiss();
  } else {
    Keyboard.dismiss();
  }
  return true;
}
