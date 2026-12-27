import { describe, expect, it } from "vitest";
import { goatBotSplitEyeArt, type GoatBotSplitEyeArt } from "./botFaceHead.ts";

// Drawn by the web's own copy of this art before it was removed (apps/web/src/face/faceArt.ts at 7dde74393a9).
const AT_MEMBER_CENTRES: ReadonlyArray<readonly [Parameters<typeof goatBotSplitEyeArt>[0], GoatBotSplitEyeArt]> = [
  ["idle", {"left": {"fill": "M7.204 9.211 A0.9 0.9 0 0 1 8.994 9.399 L8.796 11.289 A0.9 0.9 0 0 1 7.006 11.101 Z", "stroke": ""}, "right": {"fill": "M12.506 9.399 A0.9 0.9 0 0 1 14.296 9.211 L14.494 11.101 A0.9 0.9 0 0 1 12.704 11.289 Z", "stroke": ""}}],
  ["reading", {"left": {"fill": "M7.264 10.199 A0.81 0.81 0 0 1 8.876 10.368 L8.736 11.701 A0.81 0.81 0 0 1 7.124 11.532 Z", "stroke": ""}, "right": {"fill": "M12.624 10.368 A0.81 0.81 0 0 1 14.236 10.199 L14.376 11.532 A0.81 0.81 0 0 1 12.764 11.701 Z", "stroke": ""}, "accent": "M9.65 14.3 H11.85"}],
  ["working", {"left": {"fill": "M7.117 10.337 A0.9 0.9 0 0 1 8.908 10.525 L8.883 10.763 A0.9 0.9 0 0 1 7.092 10.575 Z", "stroke": ""}, "right": {"fill": "M12.592 10.525 A0.9 0.9 0 0 1 14.383 10.337 L14.408 10.575 A0.9 0.9 0 0 1 12.617 10.763 Z", "stroke": ""}, "accent": "M9.7 13.9 Q10.75 14.45 11.8 13.9"}],
  ["connecting", {"left": {"fill": "M7.1 9.903 L8.9 9.903 A0.9 1.554 0 0 1 7.1 9.903 Z", "stroke": ""}, "right": {"fill": "M12.6 9.903 L14.4 9.903 A0.9 1.554 0 0 1 12.6 9.903 Z", "stroke": ""}, "eyesOpacity": 0.72}],
  ["waiting", {"left": {"fill": "", "stroke": "M6.6 10.85 Q8 9.05 9.4 10.85"}, "right": {"fill": "M12.506 9.399 A0.9 0.9 0 0 1 14.296 9.211 L14.494 11.101 A0.9 0.9 0 0 1 12.704 11.289 Z", "stroke": ""}, "accent": "M9.5 13.7 Q10.75 14.6 12 13.7"}],
  ["failed", {"left": {"fill": "", "stroke": "M9.2 9.95 L6.8 11.05"}, "right": {"fill": "", "stroke": "M12.3 9.95 L14.7 11.05"}, "accent": "M9.5 14.45 Q10.75 13.55 12 14.45"}],
  ["finished", {"left": {"fill": "", "stroke": "M6.6 11.15 Q8 8.75 9.4 11.15"}, "right": {"fill": "", "stroke": "M12.1 11.15 Q13.5 8.75 14.9 11.15"}, "accent": "M9.15 13.5 Q10.75 14.95 12.35 13.5"}],
];

describe("goatBotSplitEyeArt", () => {
  it.each(AT_MEMBER_CENTRES)("draws the %s eyes at another head's eye centres", (state, art) => {
    expect(goatBotSplitEyeArt(state, { left: 8, right: 13.5, y: 10.25 })).toEqual(art);
  });

  it("uses GOAT's own centres when none are given", () => {
    expect(goatBotSplitEyeArt("reading").accent).toBe("M10.9 16.45 H13.1");
    for (const [state] of AT_MEMBER_CENTRES) {
      expect(goatBotSplitEyeArt(state), state).toEqual(goatBotSplitEyeArt(state, { left: 8.9, right: 15.1, y: 12.4 }));
    }
  });
});
