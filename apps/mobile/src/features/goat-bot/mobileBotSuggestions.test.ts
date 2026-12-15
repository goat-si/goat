import { expect, it } from "vite-plus/test";

import { fallbackTranslate } from "../../i18n/safeGT";
import { mobileBotSettingsParams, mobileBotSuggestions, type MobileBotSuggestionId } from "./mobileBotSuggestions";

const base: Parameters<typeof mobileBotSuggestions>[0] = {
  botName: "Scout",
  member: true,
  computers: 1,
  canPair: true,
  routines: 0,
  canDraftRoutine: true,
  canCustomize: true,
  hidden: new Set<MobileBotSuggestionId>(),
};
const ids = (input: Partial<typeof base>) =>
  mobileBotSuggestions({ ...base, ...input }, fallbackTranslate).map((item) => item.id);

it("suggests at most two next steps, most useful first", () => {
  expect(ids({})).toEqual(["pair-computer", "new-routine"]);
  expect(ids({ computers: 3 })).toEqual(["new-routine", "customize"]);
  expect(ids({ computers: 3, routines: 2 })).toEqual(["customize"]);
});

it("suggests nothing it cannot back with data or a real action", () => {
  // Unknown computers or routines are never read as none.
  expect(ids({ computers: null, routines: null, canCustomize: false })).toEqual([]);
  expect(ids({ canPair: false, canDraftRoutine: false, canCustomize: false })).toEqual([]);
  // Until the hidden list is read, nothing shows, so a hidden card never flashes.
  expect(ids({ hidden: null })).toEqual([]);
});

it("drops hidden suggestions and lets the next one in", () => {
  expect(ids({ hidden: new Set(["pair-computer"]) })).toEqual(["new-routine", "customize"]);
  expect(ids({ hidden: new Set(["pair-computer", "new-routine", "customize"]) })).toEqual([]);
});

it("names what each button starts, never a finished result", () => {
  const [pair, routine] = mobileBotSuggestions(base, fallbackTranslate);
  expect(pair?.action).toBe("Pair a computer");
  expect(pair?.body).toContain("You'll scan a code shown on that computer.");
  expect(routine?.action).toBe("Start in chat");
  expect(routine?.body).toContain("waits in your message box until you send it");
  const main = mobileBotSuggestions({ ...base, member: false, computers: 3, routines: 1 }, fallbackTranslate);
  expect(main.map((item) => [item.title, item.action])).toEqual([
    ["Customize Scout", "Open settings"],
  ]);
});

it("pairs from Home as another computer, never as a change of the current one", () => {
  expect(mobileBotSettingsParams("SettingsEnvironmentNew")).toEqual({ intent: "add-server" });
  expect(mobileBotSettingsParams("SettingsEnvironments")).toBeUndefined();
  expect(mobileBotSettingsParams("SettingsGoatBot")).toBeUndefined();
});
