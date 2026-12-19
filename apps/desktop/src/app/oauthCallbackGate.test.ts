import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  evaluateAuthCallbackGate,
  isExactAppOrigin,
  ownCustomSchemeOf,
} from "./oauthCallbackGate.ts";

describe("oauthCallbackGate (Workstream 1c)", () => {
  it("extracts own custom scheme from applicationUrl and pins http/https dev servers to goat2-dev", () => {
    assert.equal(ownCustomSchemeOf("goat2://app/"), "goat2");
    assert.equal(ownCustomSchemeOf("goat2-nightly://app/"), "goat2-nightly");
    assert.equal(ownCustomSchemeOf("goat2-dev://app/"), "goat2-dev");
    assert.equal(ownCustomSchemeOf("goat2-preview://app/"), "goat2-preview");
    assert.equal(ownCustomSchemeOf("http://localhost:5733/"), "goat2-dev");
    assert.equal(ownCustomSchemeOf("file:///index.html"), null);
  });

  it("checks exact origin including custom schemes where URL.origin is null", () => {
    assert.equal(isExactAppOrigin("goat2://app/settings", "goat2://app/"), true);
    assert.equal(isExactAppOrigin("goat2-dev://app/settings", "goat2://app/"), false);
    assert.equal(isExactAppOrigin("goat2://other/settings", "goat2://app/"), false);
    assert.equal(isExactAppOrigin("http://localhost:5733/chat", "http://localhost:5733/"), true);
    assert.equal(isExactAppOrigin("http://localhost:9999/chat", "http://localhost:5733/"), false);
  });

  it("requires userActivation, mainFrame, exact origin, and own custom scheme", () => {
    const valid = {
      callbackUrl: "goat2://oauth/callback?state=st_1&handoff=hd_1",
      applicationUrl: "goat2://app/",
      senderFrameUrl: "goat2://app/settings/channels",
      isMainFrame: true,
      hasUserActivation: true,
    };
    assert.equal(evaluateAuthCallbackGate(valid).allowed, true);

    assert.deepEqual(
      evaluateAuthCallbackGate({ ...valid, hasUserActivation: false }),
      { allowed: false, reason: "missing_user_activation" },
    );
    assert.deepEqual(
      evaluateAuthCallbackGate({ ...valid, isMainFrame: false }),
      { allowed: false, reason: "not_main_frame" },
    );
    assert.deepEqual(
      evaluateAuthCallbackGate({ ...valid, senderFrameUrl: "https://evil.example/settings" }),
      { allowed: false, reason: "origin_mismatch" },
    );
    assert.deepEqual(
      evaluateAuthCallbackGate({
        ...valid,
        callbackUrl: "goat2-dev://oauth/callback?state=st_1&handoff=hd_1",
      }),
      { allowed: false, reason: "scheme_mismatch" },
    );
  });
});
