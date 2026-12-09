import { describe, expect, it, vi } from "vite-plus/test";
import {
  MobileOAuthError,
  redactMobileAuthError,
  resolveMobileOAuthCallbackUrl,
  runMobileOAuthSignIn,
  validateOAuthCallbackUrl,
  type MobileOAuthNativeBridge,
} from "./mobileOAuth";

describe("mobileOAuth", () => {
  it("pins custom URL scheme callbacks strictly by app variant", () => {
    expect(resolveMobileOAuthCallbackUrl("development")).toBe("goat2-dev://oauth/callback");
    expect(resolveMobileOAuthCallbackUrl("preview")).toBe("goat2-preview://oauth/callback");
    expect(resolveMobileOAuthCallbackUrl("production")).toBe("goat2://oauth/callback");
    expect(resolveMobileOAuthCallbackUrl(undefined)).toBe("goat2://oauth/callback");
  });

  it("rejects mismatched scheme, path, state nonce, or OAuth error callbacks", () => {
    const expected = "goat2-dev://oauth/callback";
    const state = "state_nonce_abcdef0123456789";

    expect(
      validateOAuthCallbackUrl(`${expected}?handoff=hf_123&state=${state}`, expected, state),
    ).toEqual({ handoffCode: "hf_123", authCode: null });

    // Cross-channel scheme rejected
    expect(() =>
      validateOAuthCallbackUrl(`goat2://oauth/callback?handoff=hf_123&state=${state}`, expected, state),
    ).toThrowError(MobileOAuthError);

    // State mismatch rejected
    expect(() =>
      validateOAuthCallbackUrl(`${expected}?handoff=hf_123&state=wrong_state`, expected, state),
    ).toThrowError(/state/i);

    // OAuth error never echoes raw description
    try {
      validateOAuthCallbackUrl(
        `${expected}?error=server_error&error_description=leaked_eyJhbGciOiJFUzI1NiJ9&state=${state}`,
        expected,
        state,
      );
      expect.unreachable("should have thrown");
    } catch (err) {
      expect(err).toBeInstanceOf(MobileOAuthError);
      expect((err as Error).message).not.toContain("eyJ");
    }
  });

  it("redacts arbitrary errors without leaking JWTs, codes, state, or room keys", () => {
    const secret = "eyJhbGciOiJFZERTQSJ9.supersecretpayload.signature123456789";
    const res = redactMobileAuthError(new Error(`auth server failed: token=${secret} code_verifier=xyz`));
    expect(res.message).not.toContain("eyJ");
    expect(res.message).not.toContain("supersecretpayload");
    expect(res.message).not.toContain("code_verifier");
    expect(res.code).toBe("sign_in_failed");
  });

  it("completes system-browser OAuth with PKCE S256, state validation, /v1/keys anchoring, and verified roster", async () => {
    const requests: Array<{ url: string; method: string; body?: string }> = [];
    let pollCalls = 0;

    const fetchImpl = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      const method = init?.method ?? "GET";
      requests.push({ url, method, body: typeof init?.body === "string" ? init.body : undefined });

      if (url.endsWith("/v1/keys")) {
        return new Response(JSON.stringify({ keys: [{ kid: "k1", pub: "K".repeat(43) }] }), {
          status: 200,
        });
      }
      if (url.endsWith("/v1/device/start")) {
        return new Response(
          JSON.stringify({ deviceCode: "dc_999", userCode: "ABCD-1234", interval: 1, expiresIn: 120 }),
          { status: 200 },
        );
      }
      if (url.endsWith("/v1/device/complete-handoff")) {
        return new Response(JSON.stringify({ ok: true }), { status: 200 });
      }
      if (url.endsWith("/v1/device/token")) {
        pollCalls++;
        if (pollCalls === 1) {
          return new Response(JSON.stringify({ error: "authorization_pending" }), { status: 428 });
        }
        return new Response(
          JSON.stringify({
            assertion: { body: "body_b64", sig: "sig_b64" },
            loginKey: { kid: "k1", pub: "K".repeat(43) },
            entitlement: "ent_token_1",
          }),
          { status: 200 },
        );
      }
      return new Response("not found", { status: 404 });
    }) as unknown as typeof fetch;

    const native: MobileOAuthNativeBridge = {
      newIdentity: vi.fn(async () => ({ noiseKey: "N".repeat(43), noisePub: "P".repeat(43) })),
      signPubFromKey: vi.fn(async () => "S".repeat(43)),
      normalizePenDeviceName: vi.fn(async () => "juns-iphone"),
      signDeviceStartProof: vi.fn(async () => "start_proof_sig"),
      signDevicePollProof: vi.fn(async () => "poll_proof_sig"),
      verifyLoginToken: vi.fn(async () => ({
        accountId: "acct_123",
        sub: "sub_123",
        email: "jun@trygoat.ai",
        displayName: "Jun",
        provider: "google",
        meshId: "mesh_abc",
        members: [{ nodeId: "aaaaaaaaaaaaaaaaaaaaaaaaaa", noisePub: "M".repeat(43), name: "Mac Studio" }],
        expiresAtSec: 2_000_000_000,
      })),
    };

    let openedAuthUrl = "";
    const openAuthSession = vi.fn(async (url: string, redirectUrl: string) => {
      openedAuthUrl = url;
      const parsed = new URL(url);
      const state = parsed.searchParams.get("state") ?? "";
      return { type: "success", url: `${redirectUrl}?handoff=hf_ok_1&state=${encodeURIComponent(state)}` };
    });

    const session = await runMobileOAuthSignIn(
      {
        provider: "google",
        appVariant: "development",
        channel: "dev",
        deviceName: "Jun's iPhone",
      },
      {
        native,
        fetchImpl,
        openAuthSession,
        getRandomBytes: (n) => new Uint8Array(n).fill(7),
        sha256Base64: async () => "c2hhMjU2X2NoYWxsZW5nZQ==",
        now: () => 1_700_000_000_000,
        sleep: async () => undefined,
      },
    );

    const parsedAuth = new URL(openedAuthUrl);
    expect(parsedAuth.pathname).toBe("/v1/oauth/google/start");
    expect(parsedAuth.searchParams.get("callback")).toBe("goat2-dev://oauth/callback");
    expect(parsedAuth.searchParams.get("code_challenge_method")).toBe("S256");
    expect(parsedAuth.searchParams.get("code_challenge")).toBe("c2hhMjU2X2NoYWxsZW5nZQ");
    expect(parsedAuth.searchParams.get("state")?.length).toBeGreaterThan(20);

    const handoffReq = requests.find((r) => r.url.endsWith("/v1/device/complete-handoff"));
    expect(handoffReq).toBeDefined();
    const handoffPayload = JSON.parse(handoffReq!.body!);
    expect(handoffPayload.handoff).toBe("hf_ok_1");
    expect(handoffPayload.deviceCode).toBe("dc_999");
    expect(typeof handoffPayload.codeVerifier).toBe("string");
    expect(handoffPayload.codeVerifier.length).toBeGreaterThan(20);

    expect(native.verifyLoginToken).toHaveBeenCalledTimes(1);
    expect(session.accountId).toBe("acct_123");
    expect(session.channel).toBe("dev");
    expect(session.roster).toEqual([
      { nodeId: "aaaaaaaaaaaaaaaaaaaaaaaaaa", noisePub: "M".repeat(43), meshId: "mesh_abc", name: "Mac Studio" },
    ]);
    expect(session.assertionJson).toBe('{"body":"body_b64","sig":"sig_b64"}');
  });
});
