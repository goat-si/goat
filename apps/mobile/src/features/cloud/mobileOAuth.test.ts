import { createHash } from "node:crypto";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("expo-crypto", () => ({
  CryptoDigestAlgorithm: { SHA256: "SHA-256" },
  CryptoEncoding: { HEX: "hex" },
  getRandomBytes: (n: number) => new Uint8Array(n).fill(1),
  digestStringAsync: async (_alg: string, input: string) =>
    createHash("sha256").update(input).digest("hex"),
}));

vi.mock("expo-web-browser", () => ({
  WebBrowserResultType: { CANCEL: "cancel", DISMISS: "dismiss" },
  openAuthSessionAsync: vi.fn(async () => ({ type: "cancel" })),
}));

import * as WebBrowser from "expo-web-browser";
import {
  buildDirectPkceOAuthUrl,
  buildMobileOAuthRedirectUri,
  constantTimeEqual,
  createMobilePkceSession,
  isAllowedMobileOAuthRedirectUri,
  isMobileOAuthCallbackLink,
  isNoBrowserAvailableError,
  MOBILE_APPROVAL_MAX_WAIT_MS,
  mobileApprovalPollDeadlineMs,
  openSystemAuthBrowser,
  parseMobileOAuthCallback,
  pollSignedMobileDeviceTokenOnce,
  redeemMobileOAuthHandoff,
  resolveMobileOAuthScheme,
  sanitizeLoginBaseUrl,
  sanitizeMobileAuthError,
} from "./mobileOAuth";

describe("mobileOAuth security invariants", () => {
  it("generates RFC 7636 PKCE S256 verifier/challenge and 192-bit CSPRNG state", async () => {
    const pkce = await createMobilePkceSession({
      getRandomBytes: (n) => Uint8Array.from({ length: n }, (_, i) => (i * 17 + 3) & 0xff),
      sha256Hex: async (input) => createHash("sha256").update(input).digest("hex"),
    });
    expect(pkce.codeChallengeMethod).toBe("S256");
    expect(pkce.codeVerifier.length).toBe(43);
    expect(pkce.state.length).toBe(32);
    const expectedChallenge = createHash("sha256")
      .update(pkce.codeVerifier)
      .digest("base64url");
    expect(pkce.codeChallenge).toBe(expectedChallenge);
    expect(pkce.codeChallenge).not.toBe(pkce.codeVerifier);
  });

  it("enforces strict redirect URI allowlist (goat2 / goat2-dev / goat2-preview only)", () => {
    expect(buildMobileOAuthRedirectUri("goat2")).toBe("goat2://oauth/callback");
    expect(buildMobileOAuthRedirectUri("goat2-dev")).toBe("goat2-dev://oauth/callback");
    expect(buildMobileOAuthRedirectUri("goat2-preview")).toBe("goat2-preview://oauth/callback");
    expect(isAllowedMobileOAuthRedirectUri("goat2://oauth/callback")).toBe(true);
    expect(isAllowedMobileOAuthRedirectUri("goat2-dev://oauth/callback")).toBe(true);

    // Negative: reject arbitrary schemes, web origins, javascript:, extra paths, credentials, queries.
    for (const bad of [
      "https://evil.example/oauth/callback",
      "http://127.0.0.1/oauth/callback",
      "javascript:alert(1)",
      "file:///etc/passwd",
      "evilapp://oauth/callback",
      "goat2://other/callback",
      "goat2://oauth/callback/extra",
      "goat2://user:pass@oauth/callback",
      "goat2://oauth/callback?injected=1",
    ]) {
      expect(isAllowedMobileOAuthRedirectUri(bad), bad).toBe(false);
    }
    expect(() => buildMobileOAuthRedirectUri("evil")).toThrow();
  });

  it("accepts the auth service's ?handoff= callback parameter (account_oauth_handoff contract)", () => {
    const expectedRedirect = "goat2://oauth/callback";
    const expectedState = "abcdef0123456789ABCDEF0123456789";
    // auth.trygoat.ai returns `<callback>?state=<state>&handoff=<g2h_ code>` after the direct-handoff OAuth start.
    expect(
      parseMobileOAuthCallback(
        "goat2://oauth/callback?state=" + expectedState + "&handoff=g2h_handoff_code_123",
        expectedRedirect,
        expectedState,
      ),
    ).toEqual({ ok: true, code: "g2h_handoff_code_123", state: expectedState });
    // When both are present the service's handoff code wins over a generic code parameter.
    expect(
      parseMobileOAuthCallback(
        "goat2://oauth/callback?code=other_code_1&state=" + expectedState + "&handoff=g2h_handoff_code_123",
        expectedRedirect,
        expectedState,
      ),
    ).toEqual({ ok: true, code: "g2h_handoff_code_123", state: expectedState });
    // The state check still guards the handoff parameter.
    expect(
      parseMobileOAuthCallback(
        "goat2://oauth/callback?state=wrong_state_value_000000000000&handoff=g2h_handoff_code_123",
        expectedRedirect,
        expectedState,
      ).ok,
    ).toBe(false);
  });

  it("resolves the redirect scheme from the build's expoConfig, never from process.env (Hermes does not inline it)", () => {
    expect(resolveMobileOAuthScheme({ scheme: "goat2-dev" })).toBe("goat2-dev");
    expect(resolveMobileOAuthScheme({ scheme: ["goat2-preview", "goat2"] })).toBe("goat2-preview");
    expect(resolveMobileOAuthScheme({ extra: { appVariant: "development" } })).toBe("goat2-dev");
    expect(resolveMobileOAuthScheme({ extra: { appVariant: "preview" } })).toBe("goat2-preview");
    // An unknown or foreign scheme never becomes the redirect target; production is the fallback.
    expect(resolveMobileOAuthScheme({ scheme: "evilapp", extra: { appVariant: "development" } })).toBe("goat2-dev");
    expect(resolveMobileOAuthScheme({ scheme: "evilapp" })).toBe("goat2");
    expect(resolveMobileOAuthScheme(null)).toBe("goat2");
    expect(resolveMobileOAuthScheme(undefined)).toBe("goat2");
    expect(buildMobileOAuthRedirectUri(resolveMobileOAuthScheme({ scheme: "goat2-dev" }))).toBe("goat2-dev://oauth/callback");
  });

  it("caps the Desktop approval wait at the request's expiry, or a fixed maximum when expiry is missing or too far", () => {
    const started = Date.parse("2026-12-12T00:00:00.000Z");
    expect(mobileApprovalPollDeadlineMs("2026-12-12T00:02:00.000Z", started)).toBe(started + 120_000);
    // Unparseable, already-past and absurdly far expiries are all bounded.
    expect(mobileApprovalPollDeadlineMs("not-a-date", started)).toBe(started + MOBILE_APPROVAL_MAX_WAIT_MS);
    expect(mobileApprovalPollDeadlineMs("", started)).toBe(started + MOBILE_APPROVAL_MAX_WAIT_MS);
    expect(mobileApprovalPollDeadlineMs("2026-12-11T23:00:00.000Z", started)).toBe(Date.parse("2026-12-11T23:00:00.000Z"));
    expect(mobileApprovalPollDeadlineMs("2027-12-12T00:00:00.000Z", started)).toBe(started + MOBILE_APPROVAL_MAX_WAIT_MS);
    expect(MOBILE_APPROVAL_MAX_WAIT_MS).toBeLessThanOrEqual(15 * 60_000);
  });

  it("rejects mismatched state, wrong scheme, or missing code on OAuth callback", () => {
    const expectedRedirect = "goat2://oauth/callback";
    const expectedState = "abcdef0123456789ABCDEF0123456789";

    const ok = parseMobileOAuthCallback(
      `goat2://oauth/callback?code=auth_code_123&state=${expectedState}`,
      expectedRedirect,
      expectedState,
    );
    expect(ok).toEqual({ ok: true, code: "auth_code_123", state: expectedState });

    // State mismatch MUST fail closed.
    const badState = parseMobileOAuthCallback(
      "goat2://oauth/callback?code=auth_code_123&state=wrong_state_value_000000000000",
      expectedRedirect,
      expectedState,
    );
    expect(badState.ok).toBe(false);

    // Wrong scheme MUST fail closed.
    const badScheme = parseMobileOAuthCallback(
      `evil://oauth/callback?code=auth_code_123&state=${expectedState}`,
      expectedRedirect,
      expectedState,
    );
    expect(badScheme.ok).toBe(false);

    // Missing code MUST fail closed.
    const missingCode = parseMobileOAuthCallback(
      `goat2://oauth/callback?state=${expectedState}`,
      expectedRedirect,
      expectedState,
    );
    expect(missingCode.ok).toBe(false);

    // Embedded credentials, port, or fragment MUST fail closed.
    for (const bad of [
      `goat2://user:pass@oauth/callback?code=c1&state=${expectedState}`,
      `goat2://oauth:8443/callback?code=c1&state=${expectedState}`,
      `goat2://oauth/callback?code=c1&state=${expectedState}#frag`,
    ]) {
      expect(parseMobileOAuthCallback(bad, expectedRedirect, expectedState).ok, bad).toBe(false);
    }
  });

  it("opens ONLY system browser via openAuthSessionAsync and rejects insecure URLs", async () => {
    const spy = vi.fn<typeof WebBrowser.openAuthSessionAsync>(async () => ({
      type: WebBrowser.WebBrowserResultType.CANCEL,
    }));
    const pkce = await createMobilePkceSession({
      getRandomBytes: (n) => new Uint8Array(n).fill(7),
      sha256Hex: async (input) => createHash("sha256").update(input).digest("hex"),
    });
    const url = buildDirectPkceOAuthUrl({
      provider: "google",
      redirectUri: "goat2://oauth/callback",
      pkce,
      userCode: "ABCD-EFGH",
    });
    const parsedUrl = new URL(url);
    expect(parsedUrl.searchParams.get("callback")).toBe("goat2://oauth/callback");
    expect(parsedUrl.searchParams.get("redirect_uri")).toBeNull();
    expect(parsedUrl.searchParams.get("code")).toBe("ABCD-EFGH");
    expect(parsedUrl.searchParams.get("code_challenge_method")).toBe("S256");
    expect(parsedUrl.searchParams.get("state")).toBe(pkce.state);
    expect(parsedUrl.searchParams.get("prompt")).toBe("select_account");

    await openSystemAuthBrowser(url, "goat2://oauth/callback", spy);
    expect(spy).toHaveBeenCalledTimes(1);

    // Reject non-HTTPS remote URLs & non-allowlisted redirect URIs.
    await expect(
      openSystemAuthBrowser("http://auth.trygoat.ai/v1/oauth/google/start", "goat2://oauth/callback", spy),
    ).rejects.toThrow(/HTTPS/i);
    await expect(
      openSystemAuthBrowser(url, "https://evil.example/cb", spy),
    ).rejects.toThrow(/allowlist/i);
    expect(() => sanitizeLoginBaseUrl("http://evil.example")).toThrow(/HTTPS/i);
  });

  it("redacts raw JWTs, Bearer secrets, query params, and JSON secret fields from auth errors", () => {
    const raw =
      'Upstream failed: Bearer tok_secret_123 eyJhbGciOiJFZERTQSJ9.eyJzdWIiOiJ1MSJ9.sig_abc123 device_code=dc_999 {"deviceCode":"dc_json_888","token":"tok_json_777","roomKey":"rk_json_666"}';
    const cleaned = sanitizeMobileAuthError(raw);
    expect(cleaned).not.toContain("eyJhbGciOiJFZERTQSJ9");
    expect(cleaned).not.toContain("tok_secret_123");
    expect(cleaned).not.toContain("dc_999");
    expect(cleaned).not.toContain("dc_json_888");
    expect(cleaned).not.toContain("tok_json_777");
    expect(cleaned).not.toContain("rk_json_666");
    expect(constantTimeEqual("abc", "abc")).toBe(true);
    expect(constantTimeEqual("abc", "abd")).toBe(false);
  });

  it("redeems verified OAuth handoff with PKCE verifier fail-closed and surfaces slowDown on poll", async () => {
    const calls: Array<{ url: string; body: string }> = [];
    const okFetch: typeof fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
      calls.push({ url: String(input), body: String(init?.body ?? "") });
      return new Response(null, { status: 204 });
    }) as typeof fetch;

    await redeemMobileOAuthHandoff({
      loginUrl: "https://auth.trygoat.ai",
      deviceCode: "dev_code_secret_123456",
      handoffCode: "handoff_secret_789012",
      codeVerifier: "verifier_secret_012345678901234567890123456789",
      fetchFn: okFetch,
    });
    expect(calls).toHaveLength(1);
    expect(calls[0]!.url).toBe("https://auth.trygoat.ai/v1/device/complete-handoff");
    expect(JSON.parse(calls[0]!.body)).toEqual({
      deviceCode: "dev_code_secret_123456",
      handoffCode: "handoff_secret_789012",
      codeVerifier: "verifier_secret_012345678901234567890123456789",
    });

    // Reject HTML captive portal fail-closed.
    const htmlFetch: typeof fetch = (async () =>
      new Response("<html>login</html>", {
        status: 200,
        headers: { "content-type": "text/html" },
      })) as typeof fetch;
    await expect(
      redeemMobileOAuthHandoff({
        deviceCode: "dev_code_secret_123456",
        handoffCode: "handoff_secret_789012",
        codeVerifier: "verifier_secret_012345678901234567890123456789",
        fetchFn: htmlFetch,
      }),
    ).rejects.toThrow(/HTML/i);

    // Surface RFC 8628 slowDown when pending.
    const slowOutcome = await pollSignedMobileDeviceTokenOnce({
      noiseKey: "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
      deviceCode: "dev_code_1",
      nativePoll: async () => ({ pending: true, slowDown: true }),
    });
    expect(slowOutcome).toEqual({ pending: true, slowDown: true });
  });
});

// #5608: Expo's rejection when Android has no browser for the sign-in page.
describe("isNoBrowserAvailableError", () => {
  it("recognises Expo's no-browser rejection by code or message, and nothing else", () => {
    expect(isNoBrowserAvailableError(Object.assign(new Error("x"), { code: "ERR_NO_MATCHING_ACTIVITY" }))).toBe(true);
    expect(
      isNoBrowserAvailableError(
        new Error(
          "Call to function 'ExpoWebBrowser.openBrowserAsync' has been rejected.\n→ Caused by: No matching browser activity found",
        ),
      ),
    ).toBe(true);
    expect(isNoBrowserAvailableError(new Error("Authentication URL must use HTTPS."))).toBe(false);
    expect(isNoBrowserAvailableError(undefined)).toBe(false);
  });
});

// #5593: a paused Android attempt takes only its own OAuth return; the whole callback is verified afterwards.
describe("isMobileOAuthCallbackLink", () => {
  it("matches the redirect URI's scheme, host and path with this attempt's state only", () => {
    const redirect = "goat2://oauth/callback";
    const state = "state-0123456789abcdef";
    expect(isMobileOAuthCallbackLink(`goat2://oauth/callback?state=${state}&handoff=h`, redirect, state)).toBe(true);
    expect(isMobileOAuthCallbackLink(`GOAT2://OAUTH/callback?state=${state}`, redirect, state)).toBe(true);
    expect(isMobileOAuthCallbackLink("goat2://oauth/callback?state=other-attempt-state00", redirect, state)).toBe(false);
    expect(isMobileOAuthCallbackLink("goat2://oauth/callback?handoff=h", redirect, state)).toBe(false);
    expect(isMobileOAuthCallbackLink(`goat2-dev://oauth/callback?state=${state}`, redirect, state)).toBe(false);
    expect(isMobileOAuthCallbackLink(`goat2://pair?pen=x&state=${state}`, redirect, state)).toBe(false);
    expect(isMobileOAuthCallbackLink(`goat2://oauth/callback/extra?state=${state}`, redirect, state)).toBe(false);
    expect(isMobileOAuthCallbackLink("not a url", redirect, state)).toBe(false);
  });
});
