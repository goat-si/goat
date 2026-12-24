import { describe, expect, it } from "vitest";

import { APP_SCHEMES, MOBILE_APP_IDENTITY, PRODUCTION_SCHEME } from "./mobileAppIdentity.ts";

describe("MOBILE_APP_IDENTITY", () => {
  it("uses GOAT 2 schemes per build variant", () => {
    expect(MOBILE_APP_IDENTITY.production.scheme).toBe("goat2");
    expect(MOBILE_APP_IDENTITY.development.scheme).toBe("goat2-dev");
    expect(MOBILE_APP_IDENTITY.preview.scheme).toBe("goat2-preview");
    expect(PRODUCTION_SCHEME).toBe("goat2");
    expect(APP_SCHEMES).toEqual(["goat2", "goat2-dev", "goat2-preview"]);
  });
});
