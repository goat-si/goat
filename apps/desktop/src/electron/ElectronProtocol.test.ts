import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  LIVE_VISUAL_SHELL_PATH,
  contentSecurityPolicyForDesktopPath,
  makeDesktopContentSecurityPolicy,
  makeLiveVisualShellContentSecurityPolicy,
} from "./ElectronProtocol.ts";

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
    // Top-level shell: nothing may embed it (GOAT Artifacts P1-C).
    assert.equal(directives.get("frame-ancestors"), "'none'");
    assert.equal(directives.get("base-uri"), "'self'");
    assert.equal(directives.get("form-action"), "'self'");
    assert.doesNotMatch(directives.get("object-src") ?? "", /https?:/i);
    assert.doesNotMatch(directives.get("script-src") ?? "", /'unsafe-inline'/i);
    assert.doesNotMatch(directives.get("script-src") ?? "", /'unsafe-eval'/i);
  });

  it("serves /live-visual-shell.html with isolated zero-egress sandbox CSP while keeping parent routes strict", () => {
    const shellPolicy = contentSecurityPolicyForDesktopPath("goat2", LIVE_VISUAL_SHELL_PATH);
    assert.equal(shellPolicy, makeLiveVisualShellContentSecurityPolicy());
    assert.match(shellPolicy, /default-src 'none'/);
    assert.match(shellPolicy, /script-src 'unsafe-inline'/);
    assert.match(shellPolicy, /style-src 'unsafe-inline'/);
    assert.match(shellPolicy, /frame-src 'none'/);
    assert.match(shellPolicy, /frame-ancestors 'self'/);
    assert.match(shellPolicy, /sandbox allow-scripts allow-forms/);
    assert.doesNotMatch(shellPolicy, /allow-same-origin/);
    assert.doesNotMatch(shellPolicy, /https?:/i);

    for (const variant of [
      "/LIVE-VISUAL-SHELL.HTML",
      "//live-visual-shell.html",
      "/%6cive-visual-shell.html",
      "/live-visual-shell.html/",
    ]) {
      assert.equal(
        contentSecurityPolicyForDesktopPath("goat2", variant),
        shellPolicy,
        `expected isolated sandbox CSP for ${variant}`,
      );
    }

    const appPolicy = contentSecurityPolicyForDesktopPath("goat2", "/index.html");
    assert.equal(appPolicy, makeDesktopContentSecurityPolicy("goat2"));
    assert.doesNotMatch(appPolicy, /script-src[^;]*'unsafe-inline'/);
  });
});
