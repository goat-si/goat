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
  openSystemAuthBrowser,
  parseMobileOAuthCallback,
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
    });
    expect(url).toContain("code_challenge_method=S256");
    expect(url).toContain(`state=${pkce.state}`);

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
});
