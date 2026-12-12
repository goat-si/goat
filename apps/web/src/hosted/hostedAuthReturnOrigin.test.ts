import { describe, expect, it } from "vitest";
import { buildHostedWebOAuthStartUrl, canonicalReturnOrigin } from "./hostedAuth.ts";

// #5587: the auth service compares return_to case-sensitively, so GOAT always sends the canonical origin. Only letter
// case is canonicalized; every other difference reaches the service as given and is judged there.
describe("hosted web sign-in return origin", () => {
  it("sends a case-variant origin in its canonical lowercase form", () => {
    expect(buildHostedWebOAuthStartUrl("google", "https://NIGHTLY.app.trygoat.ai")).toBe(
      "https://auth.trygoat.ai/v1/oauth/google/web-start?return_to=https%3A%2F%2Fnightly.app.trygoat.ai&prompt=select_account",
    );
    expect(canonicalReturnOrigin("HTTPS://App.TryGoat.AI")).toBe("https://app.trygoat.ai");
    expect(canonicalReturnOrigin("https://nightly.app.trygoat.ai")).toBe("https://nightly.app.trygoat.ai");
  });

  it("leaves anything that is not a case-only variant of an origin unchanged", () => {
    for (const raw of [
      "https://user@NIGHTLY.app.trygoat.ai",
      "https://NIGHTLY.app.trygoat.ai/",
      "https://NIGHTLY.app.trygoat.ai/path",
      "https://NIGHTLY.app.trygoat.ai:443",
      "https://NIGHTLY.app.trygoat.ai?x=1",
      "https://N\u0130GHTLY.app.trygoat.ai",
      "https://\u212Aey.example",
      "//NIGHTLY.app.trygoat.ai",
      "javascript:alert(1)",
      "not a url",
      "",
    ]) {
      expect(canonicalReturnOrigin(raw), raw).toBe(raw);
    }
  });

  it("never turns another host into an allowed one", () => {
    expect(canonicalReturnOrigin("https://NIGHTLY.app.trygoat.ai.EVIL.example")).toBe("https://nightly.app.trygoat.ai.evil.example");
    expect(canonicalReturnOrigin("https://evil.example")).toBe("https://evil.example");
  });
});
