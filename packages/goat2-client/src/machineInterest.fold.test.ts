import { describe, expect, it } from "vitest";
import { foldMachineInterest } from "./machineInterest.ts";

// The one level rule both clients share: the coordinator (Web/Desktop and the phone's fleet session) and the phone's
// socket governor, which demotes a machine it stops focusing.
describe("foldMachineInterest", () => {
  it("folds focus over visible over summary", () => {
    expect(foldMachineInterest([])).toBe("summary");
    expect(foldMachineInterest(["visible"])).toBe("visible");
    expect(foldMachineInterest(["visible", "visible"])).toBe("visible");
    expect(foldMachineInterest(["visible", "focus", "visible"])).toBe("focus");
    expect(foldMachineInterest(["focus"])).toBe("focus");
  });

  it("a hidden client holds nothing above summary", () => {
    expect(foldMachineInterest(["focus", "visible"], { hidden: true })).toBe("summary");
    expect(foldMachineInterest([], { hidden: true })).toBe("summary");
  });

  it("reads any iterable, such as a set of holds mapped to their levels", () => {
    const holds = new Set([{ level: "visible" as const }, { level: "focus" as const }]);
    expect(foldMachineInterest([...holds].map((hold) => hold.level))).toBe("focus");
    expect(foldMachineInterest(new Set(["visible" as const]))).toBe("visible");
  });
});
