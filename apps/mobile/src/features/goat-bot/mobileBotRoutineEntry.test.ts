import { describe, expect, it } from "vite-plus/test";

import { fallbackTranslate } from "../../i18n/safeGT";
import { koreanGt } from "./koreanGt.test-support";
import { mobileBotRoutineEntry } from "./mobileBotRoutineEntry";

const BOOLEANS = [true, false] as const;

describe("what the bot sheet offers for creating routines", () => {
  it("never shows New routine beside copy that says routines are created on desktop", () => {
    for (const goat2Phone of BOOLEANS)
      for (const presentationKnown of BOOLEANS)
        for (const canDraft of BOOLEANS) {
          const entry = mobileBotRoutineEntry(
            { goat2Phone, presentationKnown, canDraft },
            "GOAT Bot",
            fallbackTranslate,
          );
          const copy = `${entry.emptyNext} ${entry.footnote ?? ""}`;
          // The header action follows the chat alone: drafting a request works on every host.
          expect(entry.newRoutine).toBe(canDraft);
          expect(copy).not.toMatch(/create/i);
          // The empty card names New routine exactly when the action is on screen.
          expect(copy.includes("New routine")).toBe(canDraft);
          // The structural form never shows on a GOAT 2 phone, nor before the computer is known.
          expect(entry.checkInForm).toBe(presentationKnown && !goat2Phone);
          expect(entry.footnote).toBe(goat2Phone ? "Edit or delete routines on desktop." : null);
        }
  });

  it("says the next step in Korean on a GOAT 2 paired phone", () => {
    const entry = mobileBotRoutineEntry(
      { goat2Phone: true, presentationKnown: true, canDraft: true },
      "GOAT Bot",
      koreanGt,
    );
    expect(entry.newRoutine).toBe(true);
    expect(entry.emptyNext).toContain("새 루틴");
    expect(entry.footnote).toBe("루틴 편집과 삭제는 데스크톱에서 할 수 있어요.");
    expect(entry.footnote).not.toContain("생성");
  });
});
