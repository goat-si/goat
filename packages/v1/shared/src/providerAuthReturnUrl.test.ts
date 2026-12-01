import { describe, expect, it } from "vite-plus/test";
import { providerAuthReturnUrl } from "./providerAuthReturnUrl.ts";

describe("provider auth return destinations", () => {
  it.each(["goat2", "goat2-dev", "goat", "goat-dev", "t3code", "t3code-dev"])(
    "returns to %s Welcome and the selected settings instance",
    (scheme) => {
      expect(providerAuthReturnUrl(`${scheme}://app/welcome?code=secret#agents:machine-id`)).toBe(
        `${scheme}://app/welcome#agents:machine-id`,
      );
      expect(
        providerAuthReturnUrl(`${scheme}://app/settings/providers?instanceId=work&code=secret`),
      ).toBe(`${scheme}://app/settings/providers?instanceId=work`);
    },
  );
  it.each([
    "goat2://attacker/welcome",
    "goat2://app/welcome/../evil",
    "goat2-preview://app/welcome",
    "t3code://attacker/welcome",
    "t3code://app/welcome/../evil",
    "https://attacker.example/welcome",
    // Upstream's hosted app is not a GOAT origin.
    "https://app.t3.codes/welcome", // goat-rename: legacy
  ])("rejects %s", (url) => expect(providerAuthReturnUrl(url)).toBeUndefined());
});
