import { afterEach, expect, it } from "vitest";
import { t } from "../i18n/index.ts";
import { privacyMaskPaletteItem } from "./privacyMaskPaletteItem.tsx";
import { getPrivacyMaskEnabled, setPrivacyMaskEnabled } from "./privacyMaskStore.ts";

afterEach(() => setPrivacyMaskEnabled(false));

it("turns the mask on and off from the command palette and says what the next run does", async () => {
  const off = privacyMaskPaletteItem(getPrivacyMaskEnabled(), t);
  expect(off.description).toBe("Mask emails, paths, tokens, and hosts for screen sharing");
  expect(off.searchTerms).toContain("Screen sharing");
  await off.run();
  expect(getPrivacyMaskEnabled()).toBe(true);

  const on = privacyMaskPaletteItem(getPrivacyMaskEnabled(), t);
  expect(on.description).toBe("Show emails, paths, tokens, and hosts again");
  await on.run();
  expect(getPrivacyMaskEnabled()).toBe(false);
});
