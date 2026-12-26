import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { isVerifiedOAuthStartUrl } from "./oauthStartUrl.ts";

describe("isVerifiedOAuthStartUrl (P1-4)", () => {
  it("accepts verified GOAT account and channel OAuth-start HTTPS URLs", () => {
    for (const valid of [
      "https://auth.trygoat.ai/v1/oauth/google/start?code=ABCD&callback=http%3A%2F%2F127.0.0.1%3A4000%2Fapi%2Faccount%2Foauth%2Fcallback&state=st_1",
      "https://auth.trygoat.ai/v1/oauth/github/start?code=ABCD&state=st_2",
      "https://auth.trygoat.ai/channels/slack/authorize?state=st_3",
      "https://auth.trygoat.ai/channels/discord/authorize?state=st_4",
      "https://channels.trygoat.ai/v1/channels/slack/oauth/init?state=st_5",
      "https://channels.trygoat.ai/v1/channels/discord/oauth/authorize?state=st_6",
      "https://slack.com/oauth/v2/authorize?client_id=123&scope=chat:write&state=st_7&redirect_uri=https%3A%2F%2Fchannels.trygoat.ai%2Fv1%2Fchannels%2Fslack%2Foauth%2Fcallback",
      "https://discord.com/oauth2/authorize?client_id=123&state=st_8&redirect_uri=https%3A%2F%2Fchannels.trygoat.ai%2Fv1%2Fchannels%2Fdiscord%2Foauth%2Fcallback",
      "https://discord.com/api/oauth2/authorize?client_id=123&state=st_9&redirect_uri=https%3A%2F%2Fchannels.trygoat.ai%2Fv1%2Fchannels%2Fdiscord%2Foauth%2Fcallback",
      // Leading/trailing whitespace is trimmed consistently with openExternalUrlSafe.
      "  https://auth.trygoat.ai/v1/oauth/google/start?state=st_10  ",
    ]) {
      assert.equal(isVerifiedOAuthStartUrl(valid), true, `expected valid OAuth-start URL: ${valid}`);
    }
  });

  it("rejects arbitrary links, non-HTTPS, HPP duplicate params, wrong redirect_uri, traversal, and malformed inputs", () => {
    for (const invalid of [
      null,
      undefined,
      42,
      "",
      "   ",
      "https://github.com/goat-si/goat/pull/1",
      "https://example.com/oauth/authorize?state=st_1",
      "https://auth.trygoat.ai/device?code=8HZE-9X0V",
      "https://auth.trygoat.ai/docs?state=st_1",
      "https://auth.trygoat.ai/v1/oauth/unknown/start?state=st_1",
      "https://auth.trygoat.ai/v1/oauth/google/start",
      "https://auth.trygoat.ai/v1/oauth/google/start?state=",
      "https://auth.trygoat.ai/v1/oauth/google/start?state=a&state=b",
      "https://auth.trygoat.ai/v1/oauth/google/start?state=st_1#frag",
      "http://auth.trygoat.ai/v1/oauth/google/start?state=st_1",
      "https://user@auth.trygoat.ai/v1/oauth/google/start?state=st_1",
      "https://auth.trygoat.ai:8443/v1/oauth/google/start?state=st_1",
      "https://auth.trygoat.ai/v1/oauth/../oauth/google/start?state=st_1",
      "https://auth.trygoat.ai/v1/./oauth/google/start?state=st_1",
      "https://auth.trygoat.ai//v1/oauth/google/start?state=st_1",
      "https://auth.trygoat.ai/v1/oauth/%67oogle/start?state=st_1",
      "https://slack.com/oauth/v2/authorize?state=st_1",
      "https://slack.com/oauth/v2/authorize?state=st_1&redirect_uri=https%3A%2F%2Fevil.example%2Fv1%2Fchannels%2Fslack%2Foauth%2Fcallback",
      "https://slack.com/oauth/v2/authorize?state=st_1&redirect_uri=https%3A%2F%2Fchannels.trygoat.ai%2Fv1%2Fchannels%2Fdiscord%2Foauth%2Fcallback",
      "https://slack.com/oauth/v2/authorize?state=st_1&redirect_uri=https%3A%2F%2Fchannels.trygoat.ai%2Fv1%2Fchannels%2Fslack%2Foauth%2Fcallback&redirect_uri=https%3A%2F%2Fevil.example%2Fcb",
      "https://slack.com/oauth/v2/authorize?state=st_1&redirect_uri=http%3A%2F%2Fchannels.trygoat.ai%2Fv1%2Fchannels%2Fslack%2Foauth%2Fcallback",
      "https://slack.com/oauth/v2/authorize?state=st_1&redirect_uri=https%3A%2F%2Fchannels.trygoat.ai%2Fv1%2Fchannels%2Fslack%2Foauth%2Fcallback%3Fextra%3D1",
      "https://discord.com/oauth2/authorize?state=st_1&redirect_uri=https%3A%2F%2Fevil.example%2Fcb",
      "https://discord.com/oauth2/authorize?state=st_1&redirect_uri=https%3A%2F%2Fchannels.trygoat.ai%2Fv1%2Fchannels%2Fdiscord%2Foauth%2Fcallback&redirect_uri=https%3A%2F%2Fevil.example%2Fcb",
      "https://t.me/trygoat_ai_bot?start=st_1",
    ]) {
      assert.equal(isVerifiedOAuthStartUrl(invalid), false, `expected rejection for: ${String(invalid)}`);
    }
  });
});
