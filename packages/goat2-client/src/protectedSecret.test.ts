import { describe, expect, it } from "vitest";
import {
  PROTECTED_SECRET_ARM_DELAY_MS,
  PROTECTED_SECRET_AUTO_HIDE_MS,
  armProtectedSecret,
  createProtectedSecretState,
  isAutoHideExpired,
  isProtectedActionArmed,
  maskProtectedSecret,
  remainingArmDelayMs,
  remainingAutoHideMs,
  requestProtectedReveal,
  sanitizeAccessibleSecretLabel,
  shouldConcealFromAssistiveTree,
} from "./protectedSecret.ts";

describe("protectedSecret state machine (@goat2/client)", () => {
  it("enforces the 500ms clickjacking-defense arming delay before reveal or sensitive copy", () => {
    expect(PROTECTED_SECRET_ARM_DELAY_MS).toBe(500);
    expect(PROTECTED_SECRET_AUTO_HIDE_MS).toBe(60_000);

    const t0 = 10_000;
    const initial = createProtectedSecretState(t0);
    expect(initial.phase).toBe("arming");
    expect(initial.revealed).toBe(false);
    expect(isProtectedActionArmed(initial, t0)).toBe(false);
    expect(remainingArmDelayMs(initial, t0)).toBe(500);
    expect(remainingArmDelayMs(initial, t0 + 499)).toBe(1);

    // Clickjacking attempt before 500ms settle must be refused.
    const refused = requestProtectedReveal(initial, t0 + 250);
    expect(refused.phase).toBe("arming");
    expect(refused.revealed).toBe(false);
    expect(refused.autoHideAtMs).toBeNull();

    // At exactly 500ms the control arms and permits reveal.
    expect(isProtectedActionArmed(initial, t0 + 500)).toBe(true);
    expect(remainingArmDelayMs(initial, t0 + 500)).toBe(0);
    const armed = armProtectedSecret(initial, t0 + 500);
    expect(armed.phase).toBe("masked");
    expect(armed.revealed).toBe(false);

    const revealed = requestProtectedReveal(armed, t0 + 500);
    expect(revealed.phase).toBe("revealed");
    expect(revealed.revealed).toBe(true);
    expect(revealed.autoHideAtMs).toBe(t0 + 500 + 60_000);
  });

  it("auto-hides revealed secrets after 60 seconds and re-masks on blur or backgrounding", () => {
    const t0 = 50_000;
    const initial = createProtectedSecretState(t0);
    const revealed = requestProtectedReveal(initial, t0 + 500);
    expect(revealed.revealed).toBe(true);

    expect(remainingAutoHideMs(revealed, t0 + 500)).toBe(60_000);
    expect(isAutoHideExpired(revealed, t0 + 60_499)).toBe(false);
    expect(remainingAutoHideMs(revealed, t0 + 60_499)).toBe(1);
    expect(isAutoHideExpired(revealed, t0 + 60_500)).toBe(true);
    expect(remainingAutoHideMs(revealed, t0 + 60_500)).toBe(0);

    // Masking on timer expiry returns to armed masked state.
    const expiredMask = maskProtectedSecret(revealed, t0 + 60_500);
    expect(expiredMask.phase).toBe("masked");
    expect(expiredMask.revealed).toBe(false);
    expect(expiredMask.autoHideAtMs).toBeNull();
    expect(isProtectedActionArmed(expiredMask, t0 + 60_500)).toBe(true);

    // Masking on blur/refocus with rearm requires another 500ms settle.
    const blurred = maskProtectedSecret(revealed, t0 + 10_000, { rearm: true });
    expect(blurred.phase).toBe("arming");
    expect(blurred.revealed).toBe(false);
    expect(blurred.autoHideAtMs).toBeNull();
    expect(isProtectedActionArmed(blurred, t0 + 10_499)).toBe(false);
    expect(isProtectedActionArmed(blurred, t0 + 10_500)).toBe(true);
  });

  it("masks accessibility labels against accidental secret leakage and computes assistive concealment", () => {
    expect(sanitizeAccessibleSecretLabel("API key", "Secret value", "sk-live-secret-999")).toBe("API key");
    expect(
      sanitizeAccessibleSecretLabel("Code: sk-live-secret-999", "Verification code", "sk-live-secret-999"),
    ).toBe("Verification code");
    expect(sanitizeAccessibleSecretLabel("   ", "Hidden secret")).toBe("Hidden secret");

    expect(shouldConcealFromAssistiveTree(false, true)).toBe(true);
    expect(shouldConcealFromAssistiveTree(true, true)).toBe(true);
    expect(shouldConcealFromAssistiveTree(false, false)).toBe(false);
  });
});
