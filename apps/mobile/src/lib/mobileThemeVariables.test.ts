import { describe, expect, it } from "vite-plus/test";

import { getMobileThemeVariables, themeColorWithAlpha } from "./mobileTheme";
import { getMobileThemeRuntimeVariables } from "./mobileThemeVariables";

describe("mobile theme runtime variables", () => {
  it.each(["goat-code", "material-you"] as const)(
    "keeps the %s default Material frame distinct in both appearances",
    (themeId) => {
      for (const appearance of ["light", "dark"] as const) {
        const variables = getMobileThemeRuntimeVariables(themeId, appearance, "android");
        expect(variables["--color-header"]).toBe(
          appearance === "light" ? "rgba(234, 236, 240, 1)" : "rgba(16, 16, 19, 1)",
        );
        for (const pane of ["--color-screen", "--color-sheet-solid", "--color-drawer"] as const) {
          expect(variables["--color-header"]).not.toBe(themeColorWithAlpha(variables[pane], 1));
        }
      }
    },
  );

  it.each(["goat-code", "material-you"] as const)(
    "keeps the %s Recessed Precision 3-step hierarchy on iOS and Android",
    (themeId) => {
      for (const appearance of ["light", "dark"] as const) {
        const ios = getMobileThemeRuntimeVariables(themeId, appearance, "ios");
        const android = getMobileThemeRuntimeVariables(themeId, appearance, "android");
        expect(ios).toEqual(getMobileThemeVariables("goat-code", appearance));
        if (appearance === "light") {
          expect(ios["--color-sheet-solid"]).toBe("#f1f2f4");
          expect(ios["--color-drawer"]).toBe("#f6f6f8");
          expect(ios["--color-thread-canvas"]).toBe("#fbfcfd");
        } else {
          expect(ios["--color-sheet-solid"]).toBe("#0b0b0d");
          expect(ios["--color-drawer"]).toBe("#101013");
          expect(ios["--color-thread-canvas"]).toBe("#16171a");
        }
        expect(themeColorWithAlpha(ios["--color-thread-hover"], 1)).not.toBe(
          themeColorWithAlpha(ios["--color-drawer"], 1),
        );
        expect(themeColorWithAlpha(ios["--color-thread-hover"], 1)).not.toBe(
          themeColorWithAlpha(ios["--color-thread-selected"], 1),
        );
        for (const role of [
          "--color-screen",
          "--color-thread-canvas",
          "--color-card",
          "--color-composer-surface",
          "--color-grouped-card",
          "--color-popover",
        ] as const) {
          expect(ios[role]).toBe(android[role]);
        }
      }
    },
  );
});
