import { expect, it } from "vitest";
import { goatBotRefusedText } from "./availability.ts";

it("names the computer that refused this device", () => {
  expect(goatBotRefusedText("Remote Mac")).toBe("GOAT on Remote Mac did not accept this device");
});
