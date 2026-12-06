import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { makeDesktopContentSecurityPolicy } from "./ElectronProtocol.ts";

describe("makeDesktopContentSecurityPolicy", () => {
  it("forbids plugins/objects and restricts base-uri and form-action", () => {
    const policy = makeDesktopContentSecurityPolicy("goat2");
    const directives = new Map(
      policy.split(";").map((part) => {
        const trimmed = part.trim();
        const space = trimmed.indexOf(" ");
        return space === -1
          ? [trimmed, ""]
          : [trimmed.slice(0, space), trimmed.slice(space + 1)];
      }),
    );

    assert.equal(directives.get("default-src"), "'self'");
    assert.equal(directives.get("object-src"), "'none'");
    assert.equal(directives.get("base-uri"), "'self'");
    assert.equal(directives.get("form-action"), "'self'");
    assert.doesNotMatch(directives.get("object-src") ?? "", /https?:/i);
    assert.doesNotMatch(directives.get("script-src") ?? "", /'unsafe-inline'/i);
    assert.doesNotMatch(directives.get("script-src") ?? "", /'unsafe-eval'/i);
  });
});
