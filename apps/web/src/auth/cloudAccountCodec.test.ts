import { describe, expect, it } from "vitest";
import { buildFakeAccountSnapshot, toAccountSessionState } from "./cloudAccountCodec.ts";

describe("toAccountSessionState for a pending sign-in", () => {
  const pendingLogin = {
    provider: "google" as const,
    deviceCode: "dev",
    userCode: "8HZE-9X0V",
    verificationUri: "https://auth.example.com/device",
    expiresAtMs: Date.UTC(2026, 11, 12, 9, 15),
    intervalSec: 5,
  };

  it("carries the store's expiry into the Settings flow (#5612)", () => {
    const base = buildFakeAccountSnapshot("auth-gate");
    const waiting = toAccountSessionState({ ...base, pendingLogin, loginExpired: false });
    expect(waiting).toEqual({
      status: "signing_in",
      flow: { mode: "device_code", userCode: "8HZE-9X0V", verificationUrl: "https://auth.example.com/device", expiresAt: "2026-12-12T09:15:00.000Z", provider: "google" },
    });
    const expired = toAccountSessionState({ ...base, pendingLogin, loginExpired: true });
    expect(expired?.status === "signing_in" && expired.flow.expired).toBe(true);
    const github = toAccountSessionState({ ...base, pendingLogin: { ...pendingLogin, provider: "github" }, loginExpired: true });
    expect(github?.status === "signing_in" && github.flow.provider).toBe("github");
  });
});
