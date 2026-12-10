import { describe, expect, it } from "vite-plus/test";

import { getMobileThemeVariables, themeColorWithAlpha } from "./mobileTheme";
import { getMobileThemeRuntimeVariables } from "./mobileThemeVariables";

describe("mobile theme runtime variables", () => {
  it.each(["ios", "android"])("uses the default toolbar, drawer and canvas on %s", (platform) => {
    for (const appearance of ["light", "dark"] as const) {
      const v = getMobileThemeRuntimeVariables("goat-code", appearance, platform);
      const light = appearance === "light";
      expect(v["--color-header"]).toBe(light ? "rgba(239, 239, 238, 1)" : "rgba(34, 34, 34, 1)");
      expect(v["--color-drawer"]).toBe(light ? "#f7f7f6" : "#1b1b1b");
      expect(v["--color-screen"]).toBe(light ? "#ffffff" : "#151515");
    }
  });

  it.each(["material-you"] as const)(
    "keeps the %s default Material frame distinct in both appearances",
    (themeId) => {
      for (const appearance of ["light", "dark"] as const) {
        const variables = getMobileThemeRuntimeVariables(themeId, appearance, "android");
        expect(variables["--color-header"]).toBe(
          appearance === "light" ? "rgba(243, 243, 243, 1)" : "rgba(38, 38, 38, 1)",
        );
        for (const pane of ["--color-screen", "--color-sheet-solid", "--color-drawer"] as const) {
          expect(variables["--color-header"]).not.toBe(themeColorWithAlpha(variables[pane], 1));
        }
      }
    },
  );

  it.each(["material-you"] as const)(
    "adapts %s iPad chrome without reversing the dark desktop hierarchy",
    (themeId) => {
      for (const appearance of ["light", "dark"] as const) {
        const ios = getMobileThemeRuntimeVariables(themeId, appearance, "ios");
        const android = getMobileThemeRuntimeVariables(themeId, appearance, "android");
        if (appearance === "light") {
          expect(ios["--color-drawer"]).toBe(android["--color-header"]);
          expect(ios["--color-header"]).toBe(android["--color-header"]);
          expect(ios["--color-header-foreground"]).toBe(ios["--color-drawer-foreground"]);
        } else {
          expect(ios).toEqual(getMobileThemeVariables("goat-code", appearance));
          expect(ios["--color-drawer"]).toBe("#1b1b1b");
          expect(ios["--color-thread-canvas"]).toBe("#151515");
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
        ] as const) {
          expect(ios[role]).toBe(android[role]);
        }
      }
    },
  );
});
