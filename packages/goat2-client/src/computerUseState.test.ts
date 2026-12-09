import { describe, expect, it } from "vitest";
import { INITIAL_COMPUTER_USE_STATE, foldComputerUseState } from "./computerUseState.ts";

describe("foldComputerUseState", () => {
  it("keeps the previous state object when nothing changed", () => {
    const step = foldComputerUseState(INITIAL_COMPUTER_USE_STATE, { emergencyStopped: false });
    expect(step.state).toBe(INITIAL_COMPUTER_USE_STATE);
    expect(step.stoppedNow).toBe(false);
  });

  it("reports the moment an emergency stop starts, with its reason and time", () => {
    const step = foldComputerUseState(INITIAL_COMPUTER_USE_STATE, { emergencyStopped: true, reason: "hotkey", stoppedAt: 42 });
    expect(step.state).toEqual({ emergencyStopped: true, reason: "hotkey", stoppedAt: 42 });
    expect(step.stoppedNow).toBe(true);
    const again = foldComputerUseState(step.state, { emergencyStopped: true, reason: "hotkey", stoppedAt: 42 });
    expect(again.state).toBe(step.state);
    expect(again.stoppedNow).toBe(false);
  });

  it("drops a blank reason, a non-finite time and a non-true flag", () => {
    const step = foldComputerUseState(INITIAL_COMPUTER_USE_STATE, { emergencyStopped: "yes", reason: "  ", stoppedAt: Number.NaN });
    expect(step.state).toBe(INITIAL_COMPUTER_USE_STATE);
    const cleared = foldComputerUseState({ emergencyStopped: true, reason: "r", stoppedAt: 1 }, { emergencyStopped: false });
    expect(cleared.state).toEqual(INITIAL_COMPUTER_USE_STATE);
    expect(cleared.stoppedNow).toBe(false);
  });
});
