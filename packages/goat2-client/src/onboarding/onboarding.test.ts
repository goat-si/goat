import { describe, expect, it } from "vitest";
import {
  classifyOnboardingError,
  deriveOnboardingChecklist,
  formatOnboardingDiagnostics,
  parseOnboardingChecklistPrefs,
  parseOnboardingCheckpoint,
  reconcileOnboardingCheckpoint,
  recordCheckpointLaunchAttempt,
  redactOnboardingDiagnosticText,
  serializeOnboardingChecklistPrefs,
  serializeOnboardingCheckpoint,
  type OnboardingCheckpoint,
  type OnboardingErrorCode,
} from "./index.ts";

describe("redactOnboardingDiagnosticText", () => {
  it("redacts headers, tokens, JWTs, pairing URIs, URL fragments, proxy creds, tailnet IDs, labeled codes, and user paths", () => {
    const raw = [
      "Authorization: Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjMifQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c",
      "Authorization: DPoP eyJhbGciOiJFUzI1NiJ9.eyJodG0iOiJQT1NUIn0.sig1234567890",
      "X-GOAT-Token: g2s1.secret_payload_token_value",
      "https://alice:supersecret@proxy.corp.local:8080/api?token=abc123&code=xyz789#access_token=fragsecret&state=st1",
      "goat2://pair?pen=eyJwZW4iOiJzZWNyZXQifQ&invite=INV-SECRET-99",
      "tskey-auth-k1234567890CNTRL-abcdefghijklmnop",
      "host=mac-studio.tail9f8e7d.ts.net",
      "sas_code=482913 pairing_code: AB12-CD34",
      "sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789",
      "path=/Users/jun/.goat2/config.json C:\\Users\\alice\\AppData\\goat.db",
      "raw_hex=0123456789abcdef0123456789abcdef",
      "os error 65 status 503",
    ].join("\n");

    const redacted = redactOnboardingDiagnosticText(raw);

    expect(redacted).not.toContain("SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c");
    expect(redacted).not.toContain("sig1234567890");
    expect(redacted).not.toContain("secret_payload_token_value");
    expect(redacted).not.toContain("alice:supersecret");
    expect(redacted).not.toContain("abc123");
    expect(redacted).not.toContain("fragsecret");
    expect(redacted).not.toContain("eyJwZW4iOiJzZWNyZXQifQ");
    expect(redacted).not.toContain("INV-SECRET-99");
    expect(redacted).not.toContain("k1234567890CNTRL");
    expect(redacted).not.toContain("tail9f8e7d");
    expect(redacted).not.toContain("482913");
    expect(redacted).not.toContain("AB12-CD34");
    expect(redacted).not.toContain("sk-ant-api03");
    expect(redacted).not.toContain("/Users/jun/");
    expect(redacted).not.toContain("\\Users\\alice\\");
    expect(redacted).not.toContain("0123456789abcdef0123456789abcdef");

    // Non-secret diagnostic signals must remain intact.
    expect(redacted).toContain("os error 65");
    expect(redacted).toContain("status 503");
    expect(redacted).toContain("[REDACTED]");
  });

  it("redacts camelCase credentials, non-Bearer Authorization headers, and multiline draft query strings", () => {
    const raw = [
      '{"accessToken":"opaque_secret_tok_987654","hostToken":"host_tok_abcde","pairingCode":"123-456"}',
      "accessToken=opaque_secret_tok_987654&refreshToken=ref_secret_987654",
      "https://host.local/cb?accessToken=opaque_secret_tok_987654",
      "Authorization: ApiKey raw_api_key_secret_999",
      "Authorization: raw_opaque_header_secret_777",
    ].join("\n");
    const redacted = redactOnboardingDiagnosticText(raw);
    expect(redacted).not.toContain("opaque_secret_tok_987654");
    expect(redacted).not.toContain("host_tok_abcde");
    expect(redacted).not.toContain("123-456");
    expect(redacted).not.toContain("ref_secret_987654");
    expect(redacted).not.toContain("raw_api_key_secret_999");
    expect(redacted).not.toContain("raw_opaque_header_secret_777");

    const draftJson = serializeOnboardingCheckpoint({
      version: 1,
      surface: "web",
      stage: "pair",
      updatedAtMs: 1_765_320_000_000,
      restoreAttempts: 0,
      lastSessionId: "s1",
      draft: { hostHint: "https://host.local/path?foo=bar\nsecond_line" },
    });
    expect(parseOnboardingCheckpoint(draftJson)?.draft.hostHint).toBe("https://host.local/path");
  });

  it("truncates oversized inputs safely without failing", () => {
    const huge = "x".repeat(20_000) + " Bearer secret_tail_token_12345";
    const redacted = redactOnboardingDiagnosticText(huge);
    expect(redacted.length).toBeLessThanOrEqual(8_300);
    expect(redacted).not.toContain("secret_tail_token_12345");
  });
});

describe("classifyOnboardingError", () => {
  const cases: ReadonlyArray<{
    readonly name: string;
    readonly input: string;
    readonly context?: Parameters<typeof classifyOnboardingError>[1];
    readonly expected: OnboardingErrorCode;
  }> = [
    { name: "camera denied", input: "camera_denied: AVCaptureDevice permission denied", expected: "camera_denied" },
    { name: "disk full", input: "ENOSPC: no space left on device (SQLITE_FULL)", expected: "disk_full" },
    // #5619: the host's own spelling of a failed settings write on each platform (Rust io::Error text).
    { name: "disk full from the host (macOS, Linux)", input: "appearance settings not saved: No space left on device (os error 28)", expected: "disk_full" },
    { name: "disk full from the host (Windows)", input: "appearance settings not saved: There is not enough space on the disk. (os error 112)", expected: "disk_full" },
    { name: "disk quota (Linux)", input: "appearance settings not saved: Disk quota exceeded (os error 122)", expected: "disk_full" },
    { name: "disk quota (macOS)", input: "appearance settings not saved: Disc quota exceeded (os error 69)", expected: "disk_full" },
    { name: "a Linux errno that Windows uses for a full disk", input: "connect failed: Host is down (os error 112)", expected: "unknown" },
    { name: "port busy", input: "listen EADDRINUSE: address already in use 127.0.0.1:4312", expected: "port_busy" },
    { name: "mesh conflict", input: "This machine is already in a mesh with another home voter", expected: "non_solo_mesh_conflict" },
    { name: "wrong channel / outdated", input: "remote_outdated: client not supported, update GOAT 2", expected: "wrong_channel_or_version" },
    { name: "machine no longer lists phone", input: "Studio no longer lists this phone (it was removed or replaced there). Pair this phone with Studio again.", expected: "machine_unlisted" },
    { name: "stale pairing link", input: "Pairing token expired or already used (4401 not_listed)", expected: "stale_or_expired_link" },
    { name: "clock skew wins over tls", input: "Error: CERT_NOT_YET_VALID x509 certificate is not yet valid", expected: "clock_skew" },
    { name: "captive portal HTML response", input: "SyntaxError: Unexpected token '<', \"<!doctype html>\" is not valid JSON", expected: "captive_portal" },
    { name: "captive portal HTTP 511", input: "HTTP 511 Network Authentication Required", expected: "captive_portal" },
    { name: "tls proxy cert", input: "UNABLE_TO_VERIFY_LEAF_SIGNATURE: self-signed certificate in chain", expected: "tls_proxy" },
    { name: "proxy 407", input: "HTTP 407 Proxy Authentication Required", expected: "tls_proxy" },
    { name: "offline context", input: "TypeError: Failed to fetch", context: { deviceOnline: false }, expected: "offline" },
    { name: "local network denied on iOS os error 65", input: "connect failed: os error 65 No route to host 192.168.1.42", context: { platform: "ios" }, expected: "local_network_denied" },
    { name: "local network policy denied", input: "local_network_denied: kDNSServiceErr_PolicyDenied", expected: "local_network_denied" },
    { name: "firewall blocked non-LAN", input: "Connection blocked by firewall (EHOSTUNREACH 198.51.100.10)", context: { platform: "linux" }, expected: "firewall_blocked" },
    { name: "dns / tailnet MagicDNS", input: "getaddrinfo ENOTFOUND mac.tail1234.ts.net", expected: "dns_or_magicdns" },
    { name: "rate limited 429", input: "HTTP 429 Too Many Requests (Retry-After: 30)", expected: "rate_limited" },
    { name: "forbidden / waitlist 403", input: "HTTP 403 Forbidden: early access waitlist invite required", expected: "forbidden_or_waitlist" },
    { name: "auth unauthorized 401", input: "HTTP 401 Unauthorized: session expired, login required", expected: "auth_unauthorized" },
    { name: "host unreachable / asleep", input: "connect ECONNREFUSED 127.0.0.1:4312 (machine is offline)", expected: "host_unreachable_or_asleep" },
    { name: "timeout", input: "ETIMEDOUT: Timed out waiting for the host to respond.", expected: "timeout" },
    { name: "os permission denied", input: "EACCES: os error 5 permission denied reading keychain", expected: "os_permission_denied" },
    { name: "interrupted stream / missing cli", input: "spawn codex ENOENT: command not found", expected: "interrupted_or_missing_cli" },
    { name: "unknown preserves message", input: "Preference rejected by custom policy", expected: "unknown" },
    { name: "ts.net ECONNREFUSED stays host_unreachable", input: "connect ECONNREFUSED my-mac.tail12345.ts.net:4111", expected: "host_unreachable_or_asleep" },
    { name: "ts.net 401 stays auth_unauthorized", input: "HTTP 401 Unauthorized from https://my-mac.tail12345.ts.net", expected: "auth_unauthorized" },
    { name: "ts.net 429 stays rate_limited", input: "HTTP 429 Too Many Requests https://my-mac.tail12345.ts.net", expected: "rate_limited" },
    { name: "ts.net ETIMEDOUT stays timeout", input: "ETIMEDOUT connecting to my-mac.tail12345.ts.net:4111", expected: "timeout" },
    { name: "pairing code create ECONNREFUSED stays host_unreachable", input: "Failed to create pairing code: ECONNREFUSED 127.0.0.1:4312", expected: "host_unreachable_or_asleep" },
    { name: "pairing link offline stays offline", input: "Could not fetch pairing link: ERR_INTERNET_DISCONNECTED", context: { deviceOnline: false }, expected: "offline" },
    { name: "handoff code 503 stays host_unreachable", input: "Submitting handoff code failed: HTTP 503 Service Unavailable", expected: "host_unreachable_or_asleep" },
  ];

  for (const tc of cases) {
    it(`classifies ${tc.name} as ${tc.expected}`, () => {
      const classified = classifyOnboardingError(tc.input, tc.context);
      expect(classified.code).toBe(tc.expected);
    });
  }

  it("classifies before redacting so tailnet hostnames and auth schemes are detected accurately", () => {
    const classified = classifyOnboardingError(
      "getaddrinfo ENOTFOUND office.taila1b2c3.ts.net Bearer super_secret_token_999",
    );
    expect(classified.code).toBe("dns_or_magicdns");
    expect(classified.redactedDetail).not.toContain("taila1b2c3");
    expect(classified.redactedDetail).not.toContain("super_secret_token_999");
  });

  it("formats redacted diagnostics text deterministically", () => {
    const report = formatOnboardingDiagnostics({
      error: "UNABLE_TO_VERIFY_LEAF_SIGNATURE https://bob:pw@proxy.corp?token=topsecret",
      surface: "web",
      stage: "auth",
      timestampIso: "2026-12-10T01:00:00.000Z",
      appVersion: "2.0.0-dev",
      platform: "macos",
      context: { host: "mac.tail9999.ts.net", token: "should_be_redacted" },
    });
    expect(report).toContain("Category: tls_proxy");
    expect(report).toContain("Surface: web");
    expect(report).toContain("Stage: auth");
    expect(report).toContain("Timestamp: 2026-12-10T01:00:00.000Z");
    expect(report).not.toContain("bob:pw");
    expect(report).not.toContain("topsecret");
    expect(report).not.toContain("should_be_redacted");
    expect(report).not.toContain("tail9999");
  });
});

describe("onboarding checkpoint recovery", () => {
  const NOW = 1_765_320_000_000;

  it("round-trips valid checkpoints while stripping secret draft keys and capping free text", () => {
    const raw = serializeOnboardingCheckpoint({
      version: 1,
      surface: "web",
      stage: "providers",
      updatedAtMs: NOW,
      restoreAttempts: 0,
      lastSessionId: "sess-1",
      draft: {
        machineLabel: "Studio Mac",
        hostHint: "https://user:pass@studio.local?token=secret",
        selectedProviderId: "codex",
        skippedSteps: ["account"],
      },
    });
    const parsed = parseOnboardingCheckpoint(raw);
    expect(parsed).not.toBeNull();
    expect(parsed?.stage).toBe("providers");
    expect(parsed?.draft.machineLabel).toBe("Studio Mac");
    expect(parsed?.draft.hostHint).not.toContain("user:pass");
    expect(parsed?.draft.hostHint).not.toContain("secret");
  });

  it("holds checkpoint unchanged on cold boot when live truth is null (unknown)", () => {
    const cp: OnboardingCheckpoint = {
      version: 1,
      surface: "mobile",
      stage: "pair",
      updatedAtMs: NOW - 10_000,
      restoreAttempts: 0,
      lastSessionId: null,
      draft: {},
    };
    const decision = reconcileOnboardingCheckpoint(
      cp,
      {
        signedIn: null,
        accountSkipped: null,
        identityConfirmed: null,
        hasConnectedProvider: null,
        pairedCount: null,
        liveConnected: null,
        onboardingCompleted: null,
      },
      NOW,
    );
    expect(decision.action).toBe("hold");
    expect(decision.resolvedStage).toBe("pair");
  });

  it("holds auth checkpoint when signedIn is still null even if accountSkipped is already false", () => {
    const cp: OnboardingCheckpoint = {
      version: 1,
      surface: "web",
      stage: "auth",
      updatedAtMs: NOW - 5_000,
      restoreAttempts: 3,
      lastSessionId: "s3",
      draft: {},
    };
    const decision = reconcileOnboardingCheckpoint(
      cp,
      {
        signedIn: null,
        accountSkipped: false,
        identityConfirmed: null,
        hasConnectedProvider: null,
        pairedCount: null,
        liveConnected: null,
        onboardingCompleted: null,
      },
      NOW,
    );
    expect(decision.action).toBe("hold");
    expect(decision.reason).toBe("hydrating");
  });

  it("clears checkpoint when onboarding is completed or mobile is already live-connected", () => {
    const cp: OnboardingCheckpoint = {
      version: 1,
      surface: "mobile",
      stage: "pair",
      updatedAtMs: NOW - 5_000,
      restoreAttempts: 1,
      lastSessionId: "s1",
      draft: {},
    };
    const decision = reconcileOnboardingCheckpoint(
      cp,
      {
        signedIn: null,
        accountSkipped: null,
        identityConfirmed: null,
        hasConnectedProvider: null,
        pairedCount: 1,
        liveConnected: true,
        onboardingCompleted: false,
      },
      NOW,
    );
    expect(decision.action).toBe("clear_complete");
    expect(decision.resolvedStage).toBe("complete");
  });

  it("advances paired-but-offline mobile checkpoint to verify_connection instead of regressing to pair", () => {
    const cp: OnboardingCheckpoint = {
      version: 1,
      surface: "mobile",
      stage: "pair",
      updatedAtMs: NOW - 5_000,
      restoreAttempts: 0,
      lastSessionId: "s1",
      draft: {},
    };
    const decision = reconcileOnboardingCheckpoint(
      cp,
      {
        signedIn: null,
        accountSkipped: null,
        identityConfirmed: null,
        hasConnectedProvider: null,
        pairedCount: 1,
        liveConnected: false,
        onboardingCompleted: false,
      },
      NOW,
    );
    expect(decision.action).toBe("advance");
    expect(decision.resolvedStage).toBe("verify_connection");
  });

  it("discards expired or far-future skewed checkpoints but tolerates small NTP skew", () => {
    const smallFuture: OnboardingCheckpoint = {
      version: 1,
      surface: "web",
      stage: "providers",
      updatedAtMs: NOW + 60_000,
      restoreAttempts: 0,
      lastSessionId: "s1",
      draft: {},
    };
    expect(
      reconcileOnboardingCheckpoint(
        smallFuture,
        {
          signedIn: true,
          accountSkipped: false,
          identityConfirmed: true,
          hasConnectedProvider: false,
          pairedCount: 0,
          liveConnected: false,
          onboardingCompleted: false,
        },
        NOW,
      ).action,
    ).toBe("resume");

    const farFuture: OnboardingCheckpoint = { ...smallFuture, updatedAtMs: NOW + 10 * 60_000 };
    expect(
      reconcileOnboardingCheckpoint(
        farFuture,
        {
          signedIn: false,
          accountSkipped: false,
          identityConfirmed: false,
          hasConnectedProvider: false,
          pairedCount: 0,
          liveConnected: false,
          onboardingCompleted: false,
        },
        NOW,
      ),
    ).toMatchObject({ action: "reset_stale", reason: "clock_skew" });
  });

  it("counts restore attempts idempotently per sessionId and offers escape hatch at >= 3", () => {
    let cp: OnboardingCheckpoint = {
      version: 1,
      surface: "web",
      stage: "auth",
      updatedAtMs: NOW,
      restoreAttempts: 0,
      lastSessionId: null,
      draft: {},
    };
    cp = recordCheckpointLaunchAttempt(cp, "boot-1", NOW);
    cp = recordCheckpointLaunchAttempt(cp, "boot-1", NOW + 100);
    expect(cp.restoreAttempts).toBe(1);
    cp = recordCheckpointLaunchAttempt(cp, "boot-2", NOW + 200);
    cp = recordCheckpointLaunchAttempt(cp, "boot-3", NOW + 300);
    expect(cp.restoreAttempts).toBe(3);

    const decision = reconcileOnboardingCheckpoint(
      cp,
      {
        signedIn: false,
        accountSkipped: false,
        identityConfirmed: false,
        hasConnectedProvider: false,
        pairedCount: 0,
        liveConnected: false,
        onboardingCompleted: false,
      },
      NOW + 400,
    );
    expect(decision.action).toBe("escape_hatch");
    expect(decision.reason).toBe("repeated_crash");
  });
});

describe("deriveOnboardingChecklist", () => {
  it("computes counts, re-entrant collapse state, and attention status for paired-but-offline mobile", () => {
    const state = deriveOnboardingChecklist({
      surface: "mobile",
      dismissed: false,
      steps: {
        account: { applicable: false, completed: false, skipped: false },
        providers: { applicable: false, completed: false, skipped: false },
        pair_machine: { applicable: true, completed: true, skipped: false },
        verify_connection: { applicable: true, completed: false, skipped: false, hasError: true },
        notifications: { applicable: true, completed: false, skipped: true },
        computer_use: { applicable: false, completed: false, skipped: false },
      },
    });
    expect(state.totalCount).toBe(3);
    expect(state.completedCount).toBe(1);
    expect(state.remainingCount).toBe(2);
    expect(state.allDone).toBe(false);
    expect(state.collapsed).toBe(false);
    expect(state.items.find((i) => i.id === "verify_connection")?.status).toBe("attention");
    expect(state.items.find((i) => i.id === "notifications")?.status).toBe("skipped");
  });

  it("round-trips checklist prefs safely on corrupt input", () => {
    expect(parseOnboardingChecklistPrefs("{bad json")).toEqual({ dismissed: false, dismissedAtMs: null });
    const serialized = serializeOnboardingChecklistPrefs({ dismissed: true, dismissedAtMs: 1_765_320_000_000 });
    expect(parseOnboardingChecklistPrefs(serialized)).toEqual({
      dismissed: true,
      dismissedAtMs: 1_765_320_000_000,
    });
  });
});
