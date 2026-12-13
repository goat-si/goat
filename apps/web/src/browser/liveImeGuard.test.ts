import { describe, expect, it } from "vitest";

import {
  LIVE_IME_POST_COMMIT_WINDOW_MS,
  beginLiveImeComposition,
  createLiveImeGuard,
  endLiveImeComposition,
  ignoreLiveImeInput,
  resetLiveImeGuard,
  suppressLiveImeKey,
} from "./remoteBrowserInput";

const key = (k: string, code: string, extra: { isComposing?: boolean; keyCode?: number } = {}) => ({ key: k, code, ...extra });

describe("LiveImeGuard", () => {
  it("takes every key while composing, and the keyup of a taken keydown after the composition ended (order A)", () => {
    const guard = createLiveImeGuard();
    expect(suppressLiveImeKey(guard, "down", key("Process", "KeyG", { keyCode: 229 }), 0)).toBe(true);
    beginLiveImeComposition(guard);
    expect(suppressLiveImeKey(guard, "up", key("ㅎ", "KeyG"), 1)).toBe(true);
    expect(suppressLiveImeKey(guard, "down", key("Enter", "Enter", { isComposing: true }), 2)).toBe(true);
    expect(endLiveImeComposition(guard, "한", 3)).toBe("한");
    // The Enter's keyup arrives after compositionend with isComposing false: still the IME's.
    expect(suppressLiveImeKey(guard, "up", key("Enter", "Enter"), 4)).toBe(true);
    expect(suppressLiveImeKey(guard, "down", key("Dead", "Quote"), 5)).toBe(true);
  });

  it("takes the confirming Enter keydown and its keyup that follow compositionend (order B), once", () => {
    const guard = createLiveImeGuard();
    beginLiveImeComposition(guard);
    expect(endLiveImeComposition(guard, "日本", 100)).toBe("日本");
    expect(suppressLiveImeKey(guard, "down", key("Enter", "Enter"), 110)).toBe(true);
    expect(suppressLiveImeKey(guard, "up", key("Enter", "Enter"), 130)).toBe(true);
    // The next Enter is the person's own.
    expect(suppressLiveImeKey(guard, "down", key("Enter", "Enter"), 140)).toBe(false);
    expect(suppressLiveImeKey(guard, "up", key("Enter", "Enter"), 150)).toBe(false);
  });

  it("lets Enter through after the commit window and Escape through after a commit", () => {
    const guard = createLiveImeGuard();
    endLiveImeComposition(guard, "한", 0);
    expect(suppressLiveImeKey(guard, "down", key("Escape", "Escape"), 5)).toBe(false);
    expect(suppressLiveImeKey(guard, "down", key("Enter", "Enter"), LIVE_IME_POST_COMMIT_WINDOW_MS + 1)).toBe(false);
  });

  it("treats empty, null or missing data as a cancel: nothing is sent and the trailing Escape or Enter is taken", () => {
    for (const data of ["", null, undefined, 7]) {
      const guard = createLiveImeGuard();
      beginLiveImeComposition(guard);
      expect(endLiveImeComposition(guard, data, 0)).toBeNull();
      expect(guard.lastEndedWasCancel).toBe(true);
      expect(suppressLiveImeKey(guard, "down", key("Escape", "Escape"), 10)).toBe(true);
      expect(suppressLiveImeKey(guard, "up", key("Escape", "Escape"), 20)).toBe(true);
    }
    const guard = createLiveImeGuard();
    endLiveImeComposition(guard, "", 0);
    expect(suppressLiveImeKey(guard, "down", key("Enter", "NumpadEnter"), 10)).toBe(true);
    expect(suppressLiveImeKey(guard, "up", key("Enter", "NumpadEnter"), 20)).toBe(true);
  });

  it("ignores composition input and the commit's insertText echo, but passes a space typed after a syllable", () => {
    const guard = createLiveImeGuard();
    beginLiveImeComposition(guard);
    expect(ignoreLiveImeInput(guard, { inputType: "insertCompositionText" }, "하", 0)).toBe(true);
    endLiveImeComposition(guard, "한", 10);
    expect(ignoreLiveImeInput(guard, { inputType: "insertFromComposition" }, "한", 11)).toBe(true);
    expect(ignoreLiveImeInput(guard, { inputType: "deleteCompositionText" }, "", 11)).toBe(true);
    expect(ignoreLiveImeInput(guard, { inputType: "insertText" }, "한", 12)).toBe(true);
    expect(ignoreLiveImeInput(guard, { inputType: "insertText" }, " ", 12)).toBe(false);
    expect(ignoreLiveImeInput(guard, { inputType: "insertText" }, "한", 10 + LIVE_IME_POST_COMMIT_WINDOW_MS + 1)).toBe(false);
    expect(ignoreLiveImeInput(guard, { isComposing: true, inputType: "insertText" }, "a", 100)).toBe(true);
  });

  it("forgets everything on reset", () => {
    const guard = createLiveImeGuard();
    beginLiveImeComposition(guard);
    suppressLiveImeKey(guard, "down", key("Process", "KeyA", { keyCode: 229 }), 0);
    resetLiveImeGuard(guard);
    expect(guard).toEqual(createLiveImeGuard());
    expect(suppressLiveImeKey(guard, "up", key("a", "KeyA"), 1)).toBe(false);
  });
});
