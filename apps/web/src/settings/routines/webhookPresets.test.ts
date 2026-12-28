import { describe, expect, it } from "vitest";
import type { WebhookFilterDraft, WebhookFilterOp } from "@goat2/client/scheduled-task-webhook";
import {
  EVENT_TYPE_FILTER_PATH,
  MAX_WEBHOOK_FILTER_ROWS,
  WEBHOOK_PRESETS,
  createEventTypeFilterDraft,
  formatBearerAuthHeader,
  formatJsonPreview,
  getWebhookPreset,
  inferWebhookPreset,
  maskWebhookSecret,
  maskWebhookUrl,
  parseWebhookCapturedSample,
  parseWebhookDeliveriesPayload,
  parseWebhookDeliveryRecord,
  parseWebhookFilterDraftRows,
  parseWebhookReplayPayload,
  parseWebhookSecretRotatePayload,
  parseWebhookTestEventPayload,
  removeWebhookFilterDraft,
  webhookFilterDrafts,
  type WebhookPresetId,
} from "./webhookPresets.ts";

const BULLETS_12 = "\u2022".repeat(12);
const BULLETS_8 = "\u2022".repeat(8);
const FIXTURE_TOKEN = "fixture-token-1234";

function row(path: string, op: WebhookFilterOp, value = ""): WebhookFilterDraft {
  return { id: "row-" + path + "-" + op + "-" + value, path, op, value };
}

describe("webhook preset catalog", () => {
  it("lists the six presets in order with their signature defaults", () => {
    expect(WEBHOOK_PRESETS).toEqual([
      {
        id: "simple_url",
        scheme: "BearerOrPathSecret",
        requiresSignature: false,
        defaultHeader: null,
        defaultPrefix: null,
        defaultEncoding: null,
        timestampHeader: null,
        editableSignatureFields: false,
      },
      {
        id: "bearer_token",
        scheme: "BearerOrPathSecret",
        requiresSignature: true,
        defaultHeader: "Authorization",
        defaultPrefix: "Bearer ",
        defaultEncoding: "hex",
        timestampHeader: null,
        editableSignatureFields: false,
      },
      {
        id: "github",
        scheme: "HmacSha256",
        requiresSignature: true,
        defaultHeader: "X-Hub-Signature-256",
        defaultPrefix: "sha256=",
        defaultEncoding: "hex",
        timestampHeader: null,
        editableSignatureFields: false,
      },
      {
        id: "slack",
        scheme: "HmacSha256",
        requiresSignature: true,
        defaultHeader: "X-Slack-Signature",
        defaultPrefix: "v0=",
        defaultEncoding: "hex",
        timestampHeader: "X-Slack-Request-Timestamp",
        editableSignatureFields: false,
      },
      {
        id: "standard_webhooks",
        scheme: "StandardWebhooksSvix",
        requiresSignature: true,
        defaultHeader: "webhook-signature",
        defaultPrefix: "v1,",
        defaultEncoding: "base64",
        timestampHeader: "webhook-timestamp",
        editableSignatureFields: false,
      },
      {
        id: "custom_hmac",
        scheme: "HmacSha256",
        requiresSignature: true,
        defaultHeader: "X-Signature-256",
        defaultPrefix: "sha256=",
        defaultEncoding: "hex",
        timestampHeader: null,
        editableSignatureFields: true,
      },
    ]);
    expect(WEBHOOK_PRESETS.filter((preset) => preset.editableSignatureFields).map((preset) => preset.id)).toEqual([
      "custom_hmac",
    ]);
    expect(WEBHOOK_PRESETS.filter((preset) => !preset.requiresSignature).map((preset) => preset.id)).toEqual([
      "simple_url",
    ]);
  });

  it("returns the catalog entry for a known id and rejects an unknown one", () => {
    for (const preset of WEBHOOK_PRESETS) {
      expect(getWebhookPreset(preset.id)).toBe(preset);
    }
    const read = (id: string) => getWebhookPreset(id as WebhookPresetId);
    expect(() => read("nope")).toThrow(/Unknown webhook preset: nope/);
  });
});

describe("inferWebhookPreset", () => {
  it.each([
    [{}, "simple_url"],
    [{ signatureSet: false }, "simple_url"],
    [{ scheme: "BearerOrPathSecret" }, "simple_url"],
    [{ scheme: "bearer_or_path_secret", signatureSet: true }, "bearer_token"],
    [{ signatureHeader: "Authorization" }, "bearer_token"],
    [{ signaturePrefix: "Bearer " }, "bearer_token"],
    [{ signatureSet: false, signatureHeader: "Authorization" }, "bearer_token"],
    [{ signatureHeader: "X-Hub-Signature-256" }, "github"],
    [{
      scheme: "hmac_sha256",
      signatureHeader: "x-hub-signature-256",
      signaturePrefix: "sha256=",
      signatureEncoding: "HEX",
    }, "github"],
    [{ signatureHeader: "X-Slack-Signature", timestampHeader: "X-Slack-Request-Timestamp" }, "slack"],
    [{ signaturePrefix: "v0=" }, "slack"],
    [{ scheme: "StandardWebhooksSvix" }, "standard_webhooks"],
    [{ scheme: "svix", signatureEncoding: "base64" }, "standard_webhooks"],
    [{ signatureHeader: "webhook-signature" }, "standard_webhooks"],
    [{ signatureEncoding: "base64" }, "standard_webhooks"],
    [{ timestampHeader: "webhook-timestamp" }, "standard_webhooks"],
    [{ signatureHeader: "X-Signature-256", signaturePrefix: "sha256=", signatureEncoding: "hex" }, "custom_hmac"],
    [{ signatureHeader: "X-Custom-Signature" }, "custom_hmac"],
    [{ scheme: "HmacSha256" }, "custom_hmac"],
    [{ signatureSet: true }, "custom_hmac"],
    [{ signatureHeader: "X-Hub-Signature-256", signatureEncoding: "base64" }, "custom_hmac"],
    [{ preset: "slack", signatureHeader: "X-Hub-Signature-256" }, "slack"],
    [{ preset: " GitHub " }, "github"],
    [{ preset: "nope" }, "simple_url"],
  ] as const)("infers %j as %s", (input, expected) => {
    expect(inferWebhookPreset(input)).toBe(expected);
  });
});

describe("webhook filter drafts", () => {
  it("builds an event_type equals row from a fresh draft id", () => {
    const first = createEventTypeFilterDraft("  push ");
    const second = createEventTypeFilterDraft("ping");
    expect(first).toMatchObject({ path: EVENT_TYPE_FILTER_PATH, op: "equals", value: "push" });
    expect(second.value).toBe("ping");
    expect(first.id).toMatch(/^filter-\d+$/);
    expect(first.id).not.toBe(second.id);
    expect(MAX_WEBHOOK_FILTER_ROWS).toBe(16);
  });

  it("parses comparison, list, and exists rows and preserves scalar whitespace like GOAT 1", () => {
    const parsed = parseWebhookFilterDraftRows([
      row("  body.event_type  ", "equals", "  push  "),
      row("headers.x-event", "notEquals", "ping"),
      row("query.source", "startsWith", "  git "),
      row("body.action", "in", " opened, closed , merged "),
      row("headers.x-github-event", "exists", "ignored"),
      row("body", "equals", "ok"),
    ]);
    expect(parsed).toEqual({
      ok: true,
      filters: [
        { path: "body.event_type", op: "equals", value: "  push  " },
        { path: "headers.x-event", op: "notEquals", value: "ping" },
        { path: "query.source", op: "startsWith", value: "  git " },
        { path: "body.action", op: "in", value: ["opened", "closed", "merged"] },
        { path: "headers.x-github-event", op: "exists" },
        { path: "body", op: "equals", value: "ok" },
      ],
    });
  });

  it("names the first invalid row and stops at 16", () => {
    expect(parseWebhookFilterDraftRows([row("cookie", "equals", "a")])).toEqual({
      ok: false,
      rowIndex: 0,
      reason: "path",
    });
    expect(parseWebhookFilterDraftRows([row("body.event type", "equals", "a")])).toEqual({
      ok: false,
      rowIndex: 0,
      reason: "path",
    });
    expect(parseWebhookFilterDraftRows([row("body.a", "equals", "")])).toEqual({
      ok: false,
      rowIndex: 0,
      reason: "value",
    });
    expect(parseWebhookFilterDraftRows([row("body.a", "in", " , ")])).toEqual({
      ok: false,
      rowIndex: 0,
      reason: "in_values",
    });
    const badOp = { id: "bad", path: "body.a", op: "contains", value: "x" } as unknown as WebhookFilterDraft;
    expect(parseWebhookFilterDraftRows([badOp])).toEqual({ ok: false, rowIndex: 0, reason: "value" });

    const sixteen = Array.from({ length: 16 }, (_, index) => row("body.n" + String(index), "equals", "v"));
    const full = parseWebhookFilterDraftRows(sixteen);
    expect(full.ok).toBe(true);
    if (full.ok) expect(full.filters).toHaveLength(16);

    const seventeen = Array.from({ length: 17 }, (_, index) => row("body.n" + String(index), "equals", "v"));
    expect(parseWebhookFilterDraftRows(seventeen)).toEqual({ ok: false, rowIndex: 16, reason: "limit" });

    const earlyBad = Array.from({ length: 20 }, (_, index) =>
      row(index === 0 ? "nope" : "body.n" + String(index), "equals", "v"),
    );
    expect(parseWebhookFilterDraftRows(earlyBad)).toEqual({ ok: false, rowIndex: 0, reason: "path" });
  });

  it("reuses the shared draft helpers for removal and saved filters", () => {
    const kept = row("body.a", "equals", "1");
    const gone = row("body.b", "equals", "2");
    expect(removeWebhookFilterDraft([kept, gone], gone.id)).toEqual([kept]);
    expect(
      webhookFilterDrafts([
        { path: "body.event_type", op: "equals", value: "push" },
        { path: "headers.x-event", op: "in", value: ["push", "ping"] },
        { path: "query.ok", op: "exists" },
      ]).map((draft) => ({ path: draft.path, op: draft.op, value: draft.value })),
    ).toEqual([
      { path: "body.event_type", op: "equals", value: "push" },
      { path: "headers.x-event", op: "in", value: "push, ping" },
      { path: "query.ok", op: "exists", value: "" },
    ]);
  });
});

describe("webhook secret display", () => {
  it("masks every secret and never returns the whole value", () => {
    expect(maskWebhookSecret(FIXTURE_TOKEN)).toBe(BULLETS_8 + "1234");
    expect(maskWebhookSecret(FIXTURE_TOKEN)).not.toContain("fixture");
    expect(maskWebhookSecret(FIXTURE_TOKEN)).not.toBe(FIXTURE_TOKEN);
    expect(maskWebhookSecret("12345678")).toBe(BULLETS_8 + "5678");
    expect(maskWebhookSecret("12345678")).not.toBe("12345678");
    expect(maskWebhookSecret("1234567")).toBe(BULLETS_12);
    expect(maskWebhookSecret("short")).toBe(BULLETS_12);
    expect(maskWebhookSecret("")).toBe(BULLETS_12);
    expect(maskWebhookSecret(null)).toBe(BULLETS_12);
    expect(maskWebhookSecret(undefined)).toBe(BULLETS_12);
  });

  it("formats a bearer header, a masked header, or a placeholder", () => {
    expect(formatBearerAuthHeader(FIXTURE_TOKEN)).toBe("Authorization: Bearer " + FIXTURE_TOKEN);
    expect(formatBearerAuthHeader(FIXTURE_TOKEN, true)).toBe("Authorization: Bearer " + BULLETS_8 + "1234");
    expect(formatBearerAuthHeader("short", true)).toBe("Authorization: Bearer " + BULLETS_12);
    expect(formatBearerAuthHeader(null)).toBe("Authorization: Bearer <token>");
    expect(formatBearerAuthHeader(undefined)).toBe("Authorization: Bearer <token>");
    expect(formatBearerAuthHeader("   ")).toBe("Authorization: Bearer <token>");
  });

  it("masks private webhook URL path tokens and sensitive query params", () => {
    expect(maskWebhookUrl("https://hooks.goat.dev/v1/wh_prod_94f2a8c1")).toBe(
      "https://hooks.goat.dev/v1/" + BULLETS_8 + "a8c1",
    );
    expect(maskWebhookUrl("https://hooks.goat.dev/hooks/abc?token=secret_token_4321&env=prod")).toContain(
      "https://hooks.goat.dev/hooks/" + BULLETS_12,
    );
    expect(maskWebhookUrl("https://hooks.goat.dev/hooks/abc?token=secret_token_4321&env=prod")).not.toContain(
      "secret_token",
    );
    expect(maskWebhookUrl("")).toBe("");
  });
});

describe("webhook wire parsers", () => {
  it("reads a captured sample from camelCase or snake_case", () => {
    expect(parseWebhookCapturedSample({
      received_at: "2026-12-18T01:02:03Z",
      signature_verified: true,
      event_type: "push",
      headers: { "X-GitHub-Event": "push", "Content-Length": 12 },
      body: { ref: "refs/heads/goat2" },
      error: "none",
    })).toEqual({
      receivedAt: "2026-12-18T01:02:03Z",
      verified: true,
      reason: "none",
      eventType: "push",
      headers: { "X-GitHub-Event": "push", "Content-Length": "12" },
      payload: JSON.stringify({ ref: "refs/heads/goat2" }),
    });
    expect(parseWebhookCapturedSample({
      captured_sample: {
        receivedAt: "2026-12-18T00:00:00.000Z",
        verified: false,
        payload: "{}",
      },
    })).toEqual({
      receivedAt: "2026-12-18T00:00:00.000Z",
      verified: false,
      reason: null,
      eventType: null,
      headers: null,
      payload: "{}",
    });
    expect(parseWebhookCapturedSample({ receivedAt: "2026-12-18T00:00:00Z", verified: true })).toBeNull();
    expect(parseWebhookCapturedSample(null)).toBeNull();
  });

  it("reads delivery records from the UI shape and the existing outcome list", () => {
    expect(parseWebhookDeliveryRecord({
      delivery_id: "del-1",
      received_at: "2026-12-18T00:00:00Z",
      status: "verified",
      ok: true,
      payload_preview: "hi",
      event_type: "push",
      replayed_from_delivery_id: "del-0",
      run_thread_id: "thr_1",
    })).toEqual({
      deliveryId: "del-1",
      receivedAt: "2026-12-18T00:00:00Z",
      status: "verified",
      ok: true,
      source: "external",
      signatureVerified: true,
      reason: null,
      payloadPreview: "hi",
      eventType: "push",
      replayedFromDeliveryId: "del-0",
      runThreadId: "thr_1",
    });
    expect(parseWebhookDeliveryRecord({
      id: "del-2",
      receivedAt: "2026-12-18T00:00:00.000Z",
      outcome: "filtered",
      signatureVerified: true,
      error: "no match",
      body: "{\"kind\":\"push\"}",
    })).toMatchObject({
      deliveryId: "del-2",
      status: "filtered",
      ok: false,
      reason: "no match",
      payloadPreview: "{\"kind\":\"push\"}",
    });
    expect(parseWebhookDeliveryRecord({
      id: "del-3",
      received_at_ms: 0,
      outcome: "rejected_signature",
    })).toMatchObject({ deliveryId: "del-3", receivedAt: "1970-01-01T00:00:00.000Z", status: "failed", ok: false });
    expect(parseWebhookDeliveryRecord({
      id: "del-4",
      receivedAt: "2026-12-18T00:00:00Z",
      outcome: "accepted",
    })).toMatchObject({ status: "verified", ok: true });
    expect(parseWebhookDeliveryRecord({
      id: "del-5",
      receivedAt: "2026-12-18T00:00:00Z",
      outcome: "pending",
    })).toMatchObject({ status: "verified", ok: true });
    expect(parseWebhookDeliveryRecord({
      id: "del-6",
      receivedAt: "2026-12-18T00:00:00Z",
      capture_mode: true,
    })).toMatchObject({ status: "captured", ok: true });
    expect(parseWebhookDeliveryRecord({
      id: "del-7",
      receivedAt: "2026-12-18T00:00:00Z",
      status: "failed",
      outcome: "accepted",
    })).toMatchObject({ status: "failed", ok: false });
    expect(parseWebhookDeliveryRecord({
      id: "del-8",
      receivedAt: "2026-12-18T00:00:00Z",
      status: "verified",
      ok: false,
    })).toMatchObject({ status: "verified", ok: false });
    expect(parseWebhookDeliveryRecord({ id: "del-9" })).toBeNull();
    expect(parseWebhookDeliveryRecord({ delivery: {
      id: "del-10",
      receivedAt: "2026-12-18T00:00:00Z",
      outcome: "duplicate",
    }})).toMatchObject({ deliveryId: "del-10", status: "verified" });
  });

  it("reads an unsigned URL-token delivery by its outcome and keeps the signature flag", () => {
    const row = (outcome: string, extra: Record<string, unknown> = {}) =>
      parseWebhookDeliveryRecord({
        id: "whdel-1",
        receivedAt: "2026-12-18T00:00:00Z",
        outcome,
        signatureVerified: false,
        ...extra,
      });
    for (const outcome of ["accepted", "dispatched", "posted", "duplicate", "coalesced", "pending"]) {
      expect(row(outcome), outcome).toMatchObject({ status: "verified", ok: true, signatureVerified: false });
    }
    expect(row("captured")).toMatchObject({ status: "captured", ok: true, signatureVerified: false });
    expect(row("filtered")).toMatchObject({ status: "filtered", ok: false, signatureVerified: false });
    for (const outcome of ["rejected_signature", "dispatch_failed", "expired", "unknown"]) {
      expect(row(outcome), outcome).toMatchObject({ status: "failed", ok: false });
    }
    // An explicit failure still wins over the outcome.
    expect(row("accepted", { status: "failed" })).toMatchObject({ status: "failed", ok: false });
    expect(row("accepted", { verified: false })).toMatchObject({ status: "failed", ok: false });
    expect(row("accepted", { ok: false })).toMatchObject({ ok: false });
  });

  it("collects deliveries from an array or a wrapped payload and skips bad rows", () => {
    const row = {
      delivery_id: "d1",
      received_at: "2026-12-18T00:00:00Z",
      status: "verified",
      ok: true,
    };
    expect(parseWebhookDeliveriesPayload({ webhook_deliveries: [row, { nope: true }] })).toEqual([
      parseWebhookDeliveryRecord(row),
    ]);
    expect(parseWebhookDeliveriesPayload({ data: { deliveries: [row] } })).toHaveLength(1);
    expect(parseWebhookDeliveriesPayload([row])).toHaveLength(1);
    expect(parseWebhookDeliveriesPayload(null)).toEqual([]);
  });

  it("reads a secret rotation from snake_case, a nested task, or an empty payload", () => {
    const rotated = parseWebhookSecretRotatePayload({
      secret: FIXTURE_TOKEN,
      bearer_token: FIXTURE_TOKEN,
      webhook_url: "https://example.test/hooks/routine",
      rotated_at: "2026-12-18T03:04:05Z",
    });
    expect(rotated.secret).toBe(FIXTURE_TOKEN);
    expect(rotated.secretPreview).toBe(BULLETS_8 + "1234");
    expect(rotated.secretPreview).not.toBe(FIXTURE_TOKEN);
    expect(rotated.bearerToken).toBe(FIXTURE_TOKEN);
    expect(rotated.webhookUrl).toBe("https://example.test/hooks/routine");
    expect(rotated.rotatedAt).toBe("2026-12-18T03:04:05Z");

    expect(parseWebhookSecretRotatePayload({
      secret: FIXTURE_TOKEN,
      secret_preview: FIXTURE_TOKEN,
    }).secretPreview).toBe(BULLETS_8 + "1234");
    expect(parseWebhookSecretRotatePayload({
      secret: FIXTURE_TOKEN,
      secretPreview: "stored-preview",
    }).secretPreview).toBe("stored-preview");
    expect(parseWebhookSecretRotatePayload({
      task: { webhookUrl: "https://example.test/hooks/routine" },
    })).toEqual({
      secretPreview: null,
      secret: null,
      bearerToken: null,
      webhookUrl: "https://example.test/hooks/routine",
      rotatedAt: null,
    });
    expect(parseWebhookSecretRotatePayload(null)).toEqual({
      secretPreview: null,
      secret: null,
      bearerToken: null,
      webhookUrl: null,
      rotatedAt: null,
    });
    expect(
      parseWebhookSecretRotatePayload({
        secret: { id: "sec_1", name: "managed" },
        webhookSecretRotation: {
          webhookSecret: "whsec_nested_8899",
          bearerToken: "tok_nested_8899",
          webhookUrl: "https://example.test/hooks/nested",
        },
      }),
    ).toEqual({
      secretPreview: BULLETS_8 + "8899",
      secret: "whsec_nested_8899",
      bearerToken: "tok_nested_8899",
      webhookUrl: "https://example.test/hooks/nested",
      rotatedAt: null,
    });
  });

  it("reads a test event, fails when delivery or sample verification failed, and keeps nested error message", () => {
    expect(parseWebhookTestEventPayload({
      ok: true,
      delivery_record: { id: "d1", received_at: "2026-12-18T00:00:00Z", outcome: "accepted" },
      captured_sample: {
        receivedAt: "2026-12-18T00:00:01Z",
        verified: false,
        payload: "{\"a\":1}",
        reason: "mismatch",
      },
      error: { message: "check failed" },
    })).toEqual({
      ok: false,
      delivery: {
        deliveryId: "d1",
        receivedAt: "2026-12-18T00:00:00Z",
        status: "verified",
        ok: true,
        source: "external",
        signatureVerified: true,
        reason: null,
        payloadPreview: null,
        eventType: null,
        replayedFromDeliveryId: null,
        runThreadId: null,
      },
      capturedSample: {
        receivedAt: "2026-12-18T00:00:01Z",
        verified: false,
        reason: "mismatch",
        eventType: null,
        headers: null,
        payload: "{\"a\":1}",
      },
      message: "check failed",
    });
    expect(parseWebhookTestEventPayload({
      ok: true,
      delivery: {
        id: "d-bad-sig",
        received_at: "2026-12-18T00:00:00Z",
        outcome: "rejected_signature",
        reason: "Bad HMAC",
      },
    })).toMatchObject({
      ok: false,
      message: "Bad HMAC",
      delivery: { deliveryId: "d-bad-sig", status: "failed", ok: false },
    });
    // Minimal nested failure objects without display metadata must still fail the test event.
    expect(
      parseWebhookTestEventPayload({
        ok: true,
        delivery: { ok: false, signatureVerified: false, outcome: "rejected_signature" },
      }),
    ).toMatchObject({ ok: false, delivery: null });
    expect(
      parseWebhookTestEventPayload({
        ok: true,
        capturedSample: { verified: false, reason: "Signature mismatch" },
      }),
    ).toMatchObject({ ok: false, capturedSample: null, message: "Signature mismatch" });
    // Top-level failure/rejection signals must fail closed consistently with nested objects.
    expect(
      parseWebhookTestEventPayload({
        ok: true,
        outcome: "rejected_signature",
        reason: "Bad top-level signature",
      }),
    ).toMatchObject({ ok: false, message: "Bad top-level signature" });
    expect(
      parseWebhookTestEventPayload({
        ok: true,
        status: "failed",
      }),
    ).toMatchObject({ ok: false });
    // Conflicting boolean verification flags must honor ANY explicit negative flag fail-closed.
    expect(
      parseWebhookTestEventPayload({
        ok: true,
        verified: true,
        signatureVerified: false,
      }),
    ).toMatchObject({ ok: false });
    expect(
      parseWebhookTestEventPayload({
        ok: true,
        success: false,
        verified: true,
      }),
    ).toMatchObject({ ok: false });
    expect(
      parseWebhookDeliveryRecord({
        deliveryId: "d-conflict",
        receivedAt: "2026-12-18T10:00:00Z",
        verified: true,
        signatureVerified: false,
      }),
    ).toMatchObject({ deliveryId: "d-conflict", status: "failed", ok: false });
    expect(
      parseWebhookCapturedSample({
        receivedAt: "2026-12-18T10:00:00Z",
        payload: "{}",
        verified: true,
        signatureVerified: false,
      }),
    ).toMatchObject({ verified: false });
    // Explicit negative replay acknowledgments must fail closed even alongside positive aliases or delivery records.
    expect(parseWebhookReplayPayload({ ok: true, queued: false })).toMatchObject({ ok: false });
    expect(parseWebhookReplayPayload({ ok: true, accepted: false })).toMatchObject({ ok: false });
    expect(parseWebhookReplayPayload({ ok: true, replayed: false })).toMatchObject({ ok: false });
    expect(
      parseWebhookReplayPayload({
        queued: false,
        delivery: {
          id: "d-ok",
          receivedAt: "2026-12-18T10:00:00Z",
          outcome: "accepted",
          signatureVerified: true,
        },
      }),
    ).toMatchObject({ ok: false });
    expect(parseWebhookReplayPayload({ webhookDeliveryId: "whreplay-1" })).toMatchObject({ ok: true });
    expect(parseWebhookReplayPayload({ webhookDeliveryId: "whreplay-1", queued: false })).toMatchObject({
      ok: false,
    });
    expect(parseWebhookTestEventPayload({
      captured_sample: { received_at: "2026-12-18T00:00:00Z", verified: true, payload: "{}" },
    }).ok).toBe(true);
    expect(parseWebhookTestEventPayload({ error: "nope" })).toEqual({
      ok: false,
      delivery: null,
      capturedSample: null,
      message: "nope",
    });
    expect(parseWebhookTestEventPayload("nope")).toEqual({
      ok: false,
      delivery: null,
      capturedSample: null,
      message: null,
    });
  });

  it("pretty-prints JSON and leaves other text unchanged", () => {
    expect(formatJsonPreview({ a: 1, b: [2] })).toBe('{\n  "a": 1,\n  "b": [\n    2\n  ]\n}');
    expect(formatJsonPreview(' {"a":1} ')).toBe('{\n  "a": 1\n}');
    expect(formatJsonPreview("hello")).toBe("hello");
    expect(formatJsonPreview("")).toBe("");
    expect(formatJsonPreview(undefined)).toBe("");
    expect(formatJsonPreview(null)).toBe("null");
    expect(formatJsonPreview(1)).toBe("1");
    const circular: Record<string, unknown> = { name: "loop" };
    circular.self = circular;
    expect(formatJsonPreview(circular)).toBe("");
  });

  it("handles W1-A owner-initiated whtest-/whreplay- deliveries with signatureVerified:false honestly and an accepted external one by its outcome", () => {
    const ownerTestAccepted = parseWebhookDeliveryRecord({
      id: "whtest-abc123",
      taskId: "sched-1",
      receivedAt: "2026-12-18T14:00:00Z",
      outcome: "accepted",
      signatureVerified: false,
      firingAccepted: true,
      body: '{"event_type":"test"}',
    });
    expect(ownerTestAccepted).toMatchObject({
      deliveryId: "whtest-abc123",
      status: "owner",
      ok: true,
      source: "owner_test",
      signatureVerified: false,
    });

    const ownerReplayAccepted = parseWebhookDeliveryRecord({
      id: "whreplay-def456",
      taskId: "sched-1",
      receivedAt: "2026-12-18T14:01:00Z",
      outcome: "accepted",
      signatureVerified: false,
      firingAccepted: true,
      headers: { "x-goat-replay-of": "whdel-orig" },
    });
    expect(ownerReplayAccepted).toMatchObject({
      deliveryId: "whreplay-def456",
      status: "owner",
      ok: true,
      source: "owner_replay",
      signatureVerified: false,
      replayedFromDeliveryId: "whdel-orig",
    });

    const ownerCaptured = parseWebhookDeliveryRecord({
      id: "whtest-cap1",
      taskId: "sched-1",
      receivedAt: "2026-12-18T14:02:00Z",
      outcome: "captured",
      signatureVerified: false,
      firingAccepted: false,
      body: '{"event_type":"deploy.sample"}',
    });
    expect(ownerCaptured).toMatchObject({
      deliveryId: "whtest-cap1",
      status: "captured",
      ok: true,
      source: "owner_test",
      signatureVerified: false,
    });

    const ownerFailed = parseWebhookDeliveryRecord({
      id: "whtest-fail1",
      taskId: "sched-1",
      receivedAt: "2026-12-18T14:03:00Z",
      outcome: "dispatch_failed",
      signatureVerified: false,
      firingAccepted: false,
      error: "team routines cannot be triggered by webhooks yet",
    });
    expect(ownerFailed).toMatchObject({
      status: "failed",
      ok: false,
      source: "owner_test",
      signatureVerified: false,
      reason: "team routines cannot be triggered by webhooks yet",
    });

    const ownerRefusedFiring = parseWebhookDeliveryRecord({
      id: "whtest-refused",
      taskId: "sched-1",
      receivedAt: "2026-12-18T14:03:30Z",
      outcome: "accepted",
      signatureVerified: false,
      firingAccepted: false,
    });
    expect(ownerRefusedFiring).toMatchObject({ status: "failed", ok: false });

    const externalUnverified = parseWebhookDeliveryRecord({
      id: "whdel-ext1",
      taskId: "sched-1",
      receivedAt: "2026-12-18T14:04:00Z",
      outcome: "accepted",
      signatureVerified: false,
      firingAccepted: true,
    });
    expect(externalUnverified).toMatchObject({
      status: "verified",
      ok: true,
      source: "external",
      signatureVerified: false,
    });

    expect(parseWebhookReplayPayload({ webhookDeliveryId: "whreplay-1", accepted: false })).toMatchObject({
      ok: false,
    });
    expect(parseWebhookReplayPayload({ webhookDeliveryId: "whreplay-1", replayed: false })).toMatchObject({
      ok: false,
    });
  });
});
