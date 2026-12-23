import { expect, it } from "vitest";

import { generatedBotName } from "./goatBotNames.ts";

it("names a new bot after the first generated name no member uses, hidden and deleted included", () => {
  expect(generatedBotName([])).toBe("New bot");
  expect(generatedBotName([{ name: "New bot" }, { name: "New bot 2" }])).toBe("New bot 3");
  expect(generatedBotName([{ name: "New bot" }, { name: "New bot 3" }])).toBe("New bot 2");
});
