import { describe, expect, it } from "vite-plus/test";
import type { SafeGTFn } from "../../i18n/safeGT";
import {
  buildRoutineRunConfirmationCopy,
  canCreateRoutinesInTargets,
  isGoat2PairedPhonePresentation,
  isGoat2PairedPhoneTarget,
  routineStatusLabel,
} from "./operationalRoutines";

const mockGt: SafeGTFn = (source, options) => {
  if (!options) return source;
  return source.replace(/\{([a-zA-Z0-9_]+)\}/g, (match, key: string) => {
    const value = options[key];
    return value === undefined || value === null ? match : String(value);
  });
};

describe("operationalRoutines helpers", () => {
  it("identifies Goat2PenConnectionTarget presentations and gates mobile creation", () => {
    const goat2 = { entry: { target: { _tag: "Goat2PenConnectionTarget" } } };
    const v1 = { entry: { target: { _tag: "DirectUrlConnectionTarget" } } };

    expect(isGoat2PairedPhoneTarget(goat2.entry.target)).toBe(true);
    expect(isGoat2PairedPhoneTarget(v1.entry.target)).toBe(false);
    expect(isGoat2PairedPhoneTarget(null)).toBe(false);

    expect(isGoat2PairedPhonePresentation(goat2)).toBe(true);
    expect(isGoat2PairedPhonePresentation(v1)).toBe(false);

    expect(canCreateRoutinesInTargets([])).toBe(false);
    expect(canCreateRoutinesInTargets([goat2])).toBe(false);
    expect(canCreateRoutinesInTargets([goat2, v1])).toBe(true);
    expect(canCreateRoutinesInTargets([v1])).toBe(true);
  });

  it("builds explicit run-now confirmation copy naming both routine and machine", () => {
    const copy = buildRoutineRunConfirmationCopy({
      routineTitle: "Morning digest",
      machineLabel: "Mac Studio",
      gt: mockGt,
    });
    expect(copy.title).toContain("Mac Studio");
    expect(copy.message).toContain("Morning digest");
    expect(copy.message).toContain("Mac Studio");
    expect(copy.confirmText).toContain("Mac Studio");
    expect(copy.cancelText).toBe("Cancel");
  });

  it("formats Active and Paused labels", () => {
    expect(routineStatusLabel({ enabled: true }, mockGt)).toBe("Active");
    expect(routineStatusLabel({ enabled: false }, mockGt)).toBe("Paused");
  });
});
