import { describe, expect, it } from "vite-plus/test";

import {
  APP_SCHEMES,
  isSchemeOnlyUrl,
  MOBILE_APP_IDENTITY,
  PRODUCTION_SCHEME,
} from "./mobileAppIdentity.ts";

describe("MOBILE_APP_IDENTITY", () => {
  it("uses GOAT 2 schemes per build variant", () => {
    expect(MOBILE_APP_IDENTITY.production.scheme).toBe("goat2");
    expect(MOBILE_APP_IDENTITY.development.scheme).toBe("goat2-dev");
    expect(MOBILE_APP_IDENTITY.preview.scheme).toBe("goat2-preview");
    expect(PRODUCTION_SCHEME).toBe("goat2");
    expect(APP_SCHEMES).toEqual(["goat2", "goat2-dev", "goat2-preview"]);
  });
});

describe("isSchemeOnlyUrl", () => {
  it.each(["goat2://", "goat2:///", "goat2-dev://", "goat2-preview://", "GOAT2://"])(
    "accepts scheme-only GOAT 2 URL %s",
    (url) => {
      expect(isSchemeOnlyUrl(url)).toBe(true);
    },
  );

  it.each([
    "goat://",
    "goat-dev://",
    "goat-preview://",
    "t3code://",
    "goat2://threads/1",
    "goat2://pair?pairingUrl=x",
    "https://",
  ])("rejects %s", (url) => {
    expect(isSchemeOnlyUrl(url)).toBe(false);
  });
});
