// Device-local, like reduced motion. Palette selection and safe mode still own the final paint.
import { useSyncExternalStore } from "react";

export const DARK_BRIGHTNESS_KEY = "goat2:dark-brightness";
const listeners = new Set<() => void>();
let current: number | undefined;

// Keep in sync with the pre-paint read in public/theme-boot.js.
function normalize(value: number) {
  return Number.isFinite(value) ? Math.min(100, Math.max(0, Math.round(value))) : 0;
}

export function getDarkBrightness() {
  if (current === undefined) {
    try {
      current = normalize(Number(window.localStorage.getItem(DARK_BRIGHTNESS_KEY)));
    } catch {
      current = 0;
    }
  }
  return current;
}

export function subscribeDarkBrightness(listener: () => void) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function useDarkBrightness() {
  return useSyncExternalStore(subscribeDarkBrightness, getDarkBrightness, () => 0);
}

export function setDarkBrightness(value: number) {
  current = normalize(value);
  try {
    if (current) window.localStorage.setItem(DARK_BRIGHTNESS_KEY, String(current));
    else window.localStorage.removeItem(DARK_BRIGHTNESS_KEY);
    return true;
  } catch {
    return false;
  } finally {
    for (const listener of listeners) listener();
  }
}

export function reloadDarkBrightness() {
  current = undefined;
  for (const listener of listeners) listener();
}

export function __resetDarkBrightnessForTests() {
  current = undefined;
}
