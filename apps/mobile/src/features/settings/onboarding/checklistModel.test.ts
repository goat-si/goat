import { describe, expect, it } from "vite-plus/test";

import { checklistHeaderStacks, computerUseChecklistSignal } from "./checklistModel";

// #5643: the mobile checklist used to pass computer_use as never applicable, so "Set up Computer Use" never showed.
describe("computerUseChecklistSignal", () => {
  it("shows the step once a host reports Computer Use it can run, done when agents can use it", () => {
    expect(
      computerUseChecklistSignal({ platform: "darwin", running: false, tools: "unavailable" }, false),
    ).toEqual({ applicable: true, completed: false, skipped: false });
    expect(computerUseChecklistSignal({ platform: "darwin", running: true, tools: "off" }, false)).toEqual({
      applicable: true,
      completed: false,
      skipped: false,
    });
    expect(
      computerUseChecklistSignal({ platform: "linux", running: true, tools: "available" }, false),
    ).toEqual({ applicable: true, completed: true, skipped: false });
    // Older hosts report no tools field; a running driver is then the answer.
    expect(computerUseChecklistSignal({ platform: "win32", running: true }, true)).toEqual({
      applicable: true,
      completed: true,
      skipped: true,
    });
  });

  it("leaves the step out until a status arrives, and for a host that cannot run it", () => {
    expect(computerUseChecklistSignal(null, false).applicable).toBe(false);
    expect(computerUseChecklistSignal({ platform: "other", running: false }, false).applicable).toBe(false);
  });
});

// #5609: at Android 200% text the Korean header kept the title beside "체크리스트 숨기기" and wrapped it one glyph a line.
describe("checklistHeaderStacks", () => {
  it("stacks when the title cannot fit beside the action", () => {
    // Pixel 7 at display size 560 and 200% text: a 268pt header, a 240pt action, a 208pt title.
    expect(checklistHeaderStacks({ headerWidth: 268, actionWidth: 240, titleWidth: 208 })).toBe(true);
    // A long translation on a small phone at default size.
    expect(checklistHeaderStacks({ headerWidth: 288, actionWidth: 150, titleWidth: 170 })).toBe(true);
  });

  it("keeps one row when the title fits, and until everything is measured", () => {
    expect(checklistHeaderStacks({ headerWidth: 358, actionWidth: 104, titleWidth: 101 })).toBe(false);
    expect(checklistHeaderStacks({ headerWidth: 288, actionWidth: 104, titleWidth: 101 })).toBe(false);
    expect(checklistHeaderStacks({ headerWidth: 0, actionWidth: 240, titleWidth: 208 })).toBe(false);
    expect(checklistHeaderStacks({ headerWidth: 268, actionWidth: 0, titleWidth: 208 })).toBe(false);
    expect(checklistHeaderStacks({ headerWidth: 268, actionWidth: 240, titleWidth: 0 })).toBe(false);
  });
});
