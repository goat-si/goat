import { describe, expect, it } from "vite-plus/test";

import { resolvePenPairingDeepLink } from "./penPairingLink";

const TOKEN = "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-";

describe("resolvePenPairingDeepLink", () => {
  it("treats a link without a pen parameter (goat2://pair) as no pairing link", () => {
    expect(resolvePenPairingDeepLink(undefined, "release")).toBeNull();
  });

  it("rejects a present but empty or blank pen parameter as an invalid link (#5673)", () => {
    // React Navigation parses goat2://pair?pen= to { pen: "" } and goat2://pair?pen=%20 to { pen: " " }.
    expect(resolvePenPairingDeepLink("", "release")).toEqual({ valid: false });
    expect(resolvePenPairingDeepLink("   ", "release")).toEqual({ valid: false });
    expect(resolvePenPairingDeepLink("", "dev")).toEqual({ valid: false });
  });

  it("rebuilds a bare payload on this build's scheme and keeps a full pairing URL", () => {
    expect(resolvePenPairingDeepLink(TOKEN, "release")).toEqual({
      valid: true,
      payload: `goat2://pair?pen=${TOKEN}`,
    });
    expect(resolvePenPairingDeepLink(` ${TOKEN} `, "dev")).toEqual({
      valid: true,
      payload: `goat2-dev://pair?pen=${TOKEN}`,
    });
    expect(resolvePenPairingDeepLink(`goat2://pair?pen=${TOKEN}`, "release")).toEqual({
      valid: true,
      payload: `goat2://pair?pen=${TOKEN}`,
    });
  });

  it("rejects a malformed payload", () => {
    expect(resolvePenPairingDeepLink("not a valid pen payload!!", "release")).toEqual({ valid: false });
  });
});
