import { describe, expect, it, vi } from "vitest";
import type { ScheduledTaskView, ScheduledTaskWebhookDelivery } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import type { CommandBody, CommandResult } from "../../host/wire.ts";
import { createHostRoutinesStore } from "./hostAdapter.ts";

function makeTaskView(overrides: Partial<ScheduledTaskView> = {}): ScheduledTaskView {
  return {
    routineMode: null,
    scheduledTaskId: "task-1",
    title: "Webhook task",
    prompt: "Handle this webhook:\n{{body}}",
    enabled: true,
    projectId: "proj-1",
    boundThreadId: null,
    freshSession: true,
    schedule: { type: "webhook" },
    notificationPolicy: "all_runs",
    nextRunAt: null,
    lastRunStatus: "never",
    lastRun: null,
    recentRuns: [],
    recentRunsIncomplete: false,
    lastRunError: null,
    runCount: 0,
    lastRunAt: null,
    webhookUrl: null,
    webhookUrlUnavailableReason: null,
    webhookSignature: null,
    webhookSignatureSecretRef: null,
    ...overrides,
  };
}

function makeDeliveryRow(
  overrides: Partial<ScheduledTaskWebhookDelivery> = {},
): ScheduledTaskWebhookDelivery {
  return {
    id: "whdel-1",
    taskId: "task-hook",
    receivedAt: "2026-12-18T10:01:00.000Z",
    method: "POST",
    contentType: "application/json",
    bodyBytes: 24,
    outcome: "accepted",
    signatureVerified: true,
    pendingWindow: null,
    firingAccepted: true,
    missingFields: [],
    error: null,
    ...overrides,
  };
}

function makeClient(
  commandImpl: (body: CommandBody) => Promise<Omit<CommandResult, "type" | "reqId">>,
) {
  const command = vi.fn(async (body: CommandBody): Promise<CommandResult> => {
    const partial = await commandImpl(body);
    return { type: "command_result", reqId: "req-1", ...partial };
  });
  const client = {
    getSnapshot: () => ({ connection: "open" as const }),
    command,
  } as unknown as HostClient;
  return { client, command };
}

describe("createHostRoutinesStore webhook extensions (W1-A contract-aligned)", () => {
  it("serializes strict W1-A ScheduledTaskSchedule fields (scheme inside signature, no unknown top-level fields) and resolves webhookAuth/webhookPath", async () => {
    const created = makeTaskView({
      scheduledTaskId: "task-svix",
      title: "Svix billing hook",
      prompt: "Triage billing event:\n{{body}}",
      schedule: {
        type: "webhook",
        signature: {
          header: "webhook-signature",
          prefix: "v1,",
          encoding: "base64",
          secretSet: true,
        },
        filters: [
          { path: "body.event_type", op: "equals", value: "invoice.failed" },
          { path: "body.env", op: "in", value: ["prod", "staging"] },
          { path: "headers.webhook-id", op: "exists" },
        ],
      },
      webhookAuth: "standard_webhooks",
      webhookPath: "/v1/hooks/task-svix/tok_ignored_for_hmac",
      webhookUrl: "https://hooks.example.test/v1/hooks/task-svix/tok_ignored_for_hmac",
      webhookSignature: "set",
      captureMode: true,
    });
    const { client, command } = makeClient(async () => ({
      ok: true,
      value: { scheduledTask: created },
    }));

    const store = createHostRoutinesStore(client);
    const res = await store.createRoutine({
      title: "Svix billing hook",
      prompt: "Triage billing event:\n{{body}}",
      enabled: true,
      schedule: {
        type: "webhook",
        preset: "standard_webhooks",
        scheme: "StandardWebhooksSvix",
        signatureSet: true,
        signatureHeader: "webhook-signature",
        signaturePrefix: "v1,",
        signatureEncoding: "base64",
        timestampHeader: "webhook-timestamp",
        captureMode: true,
        filters: [
          { path: "body.event_type", op: "equals", value: "invoice.failed" },
          { path: "body.env", op: "in", value: ["prod", "staging"] },
          { path: "headers.webhook-id", op: "exists" },
        ],
      },
      notificationPolicy: "all_runs",
      boundThreadId: null,
    });

    expect(command).toHaveBeenCalledWith({
      type: "create_scheduled_task",
      title: "Svix billing hook",
      prompt: "Triage billing event:\n{{body}}",
      enabled: true,
      schedule: {
        type: "webhook",
        captureMode: true,
        signature: {
          header: "webhook-signature",
          prefix: "v1,",
          encoding: "base64",
          secretSet: true,
          scheme: "standard_webhooks",
        },
        filters: [
          { path: "body.event_type", op: "equals", value: "invoice.failed" },
          { path: "body.env", op: "in", value: ["prod", "staging"] },
          { path: "headers.webhook-id", op: "exists" },
        ],
      },
      notificationPolicy: "all_runs",
    });

    expect(res.ok).toBe(true);
    if (!res.ok || !res.routine || res.routine.schedule.type !== "webhook") {
      throw new Error("expected webhook routine");
    }
    expect(res.routine.schedule.preset).toBe("standard_webhooks");
    expect(res.routine.schedule.scheme).toBe("StandardWebhooksSvix");
    expect(res.routine.schedule.captureMode).toBe(true);
    expect(res.routine.schedule.filters).toHaveLength(3);
    // HMAC modes must NEVER extract path token as a Bearer credential.
    expect(res.routine.schedule.bearerToken).toBeUndefined();

    // Token-mode (webhookAuth: "url_token") extracts URL token for 1-click Bearer copy and omits signature on wire.
    const urlTokenView = makeTaskView({
      scheduledTaskId: "task-url",
      schedule: { type: "webhook" },
      webhookAuth: "url_token",
      webhookPath: "/v1/hooks/task-url/tok_url_9988",
      webhookUrl: null,
    });
    const { client: urlClient, command: urlCommand } = makeClient(async () => ({
      ok: true,
      value: { scheduledTask: urlTokenView },
    }));
    const urlRes = await createHostRoutinesStore(urlClient).createRoutine({
      title: "Simple URL hook",
      prompt: "Handle {{body}}",
      enabled: true,
      schedule: {
        type: "webhook",
        preset: "bearer_token",
        scheme: "BearerOrPathSecret",
        signatureSet: false,
      },
      notificationPolicy: "all_runs",
      boundThreadId: null,
    });
    expect(urlCommand).toHaveBeenCalledWith(
      expect.objectContaining({
        type: "create_scheduled_task",
        schedule: { type: "webhook" },
      }),
    );
    expect(urlRes.ok).toBe(true);
    if (urlRes.ok && urlRes.routine?.schedule.type === "webhook") {
      expect(urlRes.routine.schedule.scheme).toBe("BearerOrPathSecret");
      expect(urlRes.routine.schedule.webhookUrl).toContain("/v1/hooks/task-url/tok_url_9988");
      expect(urlRes.routine.schedule.bearerToken).toBe("tok_url_9988");
    }
  });

  it("wires real W1-A frames: rotate_webhook_token, update_scheduled_task (captureMode), test_webhook_task, list_webhook_deliveries, and replay_webhook_delivery", async () => {
    const { client, command } = makeClient(async (body) => {
      if (body.type === "rotate_webhook_token") {
        return {
          ok: true,
          value: {
            scheduledTask: makeTaskView({
              scheduledTaskId: "task-hook",
              schedule: { type: "webhook" },
              webhookAuth: "url_token",
              webhookPath: "/v1/hooks/task-hook/tok_rotated_7788",
              webhookUrl: "https://hooks.example.test/v1/hooks/task-hook/tok_rotated_7788",
            }),
          },
        };
      }
      if (body.type === "update_scheduled_task") {
        return {
          ok: true,
          value: {
            scheduledTask: makeTaskView({
              scheduledTaskId: "task-hook",
              schedule: { type: "webhook" },
              webhookAuth: "github",
              captureMode: true,
            }),
          },
        };
      }
      if (body.type === "test_webhook_task") {
        return {
          ok: true,
          value: { webhookDeliveryId: "whtest-1" },
        };
      }
      if (body.type === "replay_webhook_delivery") {
        return {
          ok: true,
          value: { webhookDeliveryId: "whreplay-1" },
        };
      }
      if (body.type === "list_webhook_deliveries") {
        if (body.deliveryId === "whtest-1") {
          return {
            ok: true,
            value: {
              webhookDeliveries: [
                makeDeliveryRow({
                  id: "whtest-1",
                  taskId: "task-hook",
                  outcome: "captured",
                  signatureVerified: true,
                  headers: { "content-type": "application/json" },
                  body: '{"test":true}',
                }),
              ],
            },
          };
        }
        if (body.deliveryId === "whreplay-1") {
          return {
            ok: true,
            value: {
              webhookDeliveries: [
                makeDeliveryRow({
                  id: "whreplay-1",
                  taskId: "task-hook",
                  outcome: "accepted",
                  signatureVerified: true,
                  headers: { "x-goat-replay-of": "del-2" },
                  body: '{"event_type":"deploy.done"}',
                }),
              ],
            },
          };
        }
        return {
          ok: true,
          value: {
            webhookDeliveries: [
              makeDeliveryRow({
                id: "del-1",
                taskId: "task-hook",
                outcome: "accepted",
                signatureVerified: true,
                body: '{"event_type":"deploy.done"}',
              }),
              makeDeliveryRow({
                id: "del-2",
                taskId: "task-hook",
                receivedAt: "2026-12-18T09:50:00.000Z",
                outcome: "rejected_signature",
                signatureVerified: false,
                error: "HMAC mismatch",
              }),
              makeDeliveryRow({
                id: "del-other-task",
                taskId: "other-task",
                outcome: "accepted",
                signatureVerified: true,
              }),
            ],
          },
        };
      }
      return {
        ok: false,
        error: { code: "invalid_request", reason: "unsupported_command", retryable: false, message: "unsupported" },
      };
    });

    const store = createHostRoutinesStore(client);

    const rotated = await store.rotateWebhookSecret?.("task-hook");
    expect(command).toHaveBeenCalledWith({
      type: "rotate_webhook_token",
      scheduledTaskId: "task-hook",
    });
    expect(rotated?.ok).toBe(true);
    if (rotated?.ok) {
      expect(rotated.routine?.webhookUrl).toBe("https://hooks.example.test/v1/hooks/task-hook/tok_rotated_7788");
      expect(rotated.routine?.bearerToken).toBe("tok_rotated_7788");
    }

    const captured = await store.setWebhookCaptureMode?.("task-hook", true, {
      type: "webhook",
      preset: "github",
      signatureSet: true,
      signatureHeader: "X-Hub-Signature-256",
    });
    expect(captured?.ok).toBe(true);
    expect(command).toHaveBeenCalledWith({
      type: "update_scheduled_task",
      scheduledTaskId: "task-hook",
      schedule: {
        type: "webhook",
        captureMode: true,
        signature: {
          header: "X-Hub-Signature-256",
          secretSet: true,
          scheme: "github",
        },
      },
    });

    const tested = await store.sendWebhookTestEvent?.("task-hook");
    expect(command).toHaveBeenCalledWith({
      type: "test_webhook_task",
      scheduledTaskId: "task-hook",
    });
    expect(tested?.ok).toBe(true);
    if (tested?.ok) {
      expect(tested.routine?.delivery?.deliveryId).toBe("whtest-1");
      expect(tested.routine?.capturedSample?.verified).toBe(true);
      expect(tested.routine?.capturedSample?.payload).toBe('{"test":true}');
    }

    const listed = await store.listWebhookDeliveries?.("task-hook", 15);
    expect(command).toHaveBeenCalledWith({
      type: "list_webhook_deliveries",
      scheduledTaskId: "task-hook",
    });
    expect(listed?.ok).toBe(true);
    if (listed?.ok) {
      // Cross-task delivery row is filtered out.
      expect(listed.deliveries).toHaveLength(2);
      expect(listed.deliveries[0]?.ok).toBe(true);
      expect(listed.deliveries[1]?.ok).toBe(false);
    }

    const replayed = await store.replayWebhookDelivery?.("task-hook", "del-2");
    expect(command).toHaveBeenCalledWith({
      type: "replay_webhook_delivery",
      scheduledTaskId: "task-hook",
      deliveryId: "del-2",
    });
    expect(replayed?.ok).toBe(true);
    if (replayed?.ok) {
      expect(replayed.routine?.deliveryId).toBe("whreplay-1");
      expect(replayed.routine?.replayedFromDeliveryId).toBe("del-2");
    }
  });

  it("degrades webhook commands cleanly when host returns unsupported_command", async () => {
    const { client } = makeClient(async (body) => ({
      ok: false,
      error: {
        code: "invalid_request",
        reason: "unsupported_command",
        retryable: false,
        message: `unsupported command ${body.type}`,
      },
    }));
    const store = createHostRoutinesStore(client);
    expect(await store.listWebhookDeliveries?.("task-1")).toMatchObject({ ok: false, code: "unavailable" });
    expect(await store.sendWebhookTestEvent?.("task-1")).toMatchObject({ ok: false, code: "unavailable" });
    expect(await store.replayWebhookDelivery?.("task-1", "del-1")).toMatchObject({ ok: false, code: "unavailable" });
    expect(await store.rotateWebhookSecret?.("task-1")).toMatchObject({ ok: false, code: "unavailable" });
    expect(await store.setWebhookCaptureMode?.("task-1", true)).toMatchObject({ ok: false, code: "unavailable" });
  });

  it("fails closed on empty replies, cross-task IDs, rejected deliveries, and preserves lossless W1-A schedule fields", async () => {
    const { client: emptyClient } = makeClient(async () => ({ ok: true, value: {} }));
    const emptyStore = createHostRoutinesStore(emptyClient);
    expect(await emptyStore.rotateWebhookSecret?.("task-1")).toMatchObject({ ok: false, code: "error" });
    expect(await emptyStore.setWebhookCaptureMode?.("task-1", true)).toMatchObject({ ok: false, code: "error" });
    expect(await emptyStore.sendWebhookTestEvent?.("task-1")).toMatchObject({ ok: false, code: "error" });
    expect(await emptyStore.listWebhookDeliveries?.("task-1")).toMatchObject({ ok: false, code: "error" });
    expect(await emptyStore.replayWebhookDelivery?.("task-1", "del-1")).toMatchObject({ ok: false, code: "error" });

    // Cross-task scheduledTaskId mismatch on rotate_webhook_token and setWebhookCaptureMode is rejected.
    const { client: wrongIdClient } = makeClient(async () => ({
      ok: true,
      value: {
        scheduledTask: makeTaskView({
          scheduledTaskId: "r2",
          schedule: { type: "webhook" },
          webhookAuth: "url_token",
          webhookPath: "/v1/hooks/r2/tok_other_task",
          captureMode: true,
        }),
      },
    }));
    expect(await createHostRoutinesStore(wrongIdClient).rotateWebhookSecret?.("r1")).toMatchObject({
      ok: false,
      code: "error",
    });
    expect(await createHostRoutinesStore(wrongIdClient).setWebhookCaptureMode?.("r1", true)).toMatchObject({
      ok: false,
      code: "error",
    });

    // Rejected delivery fetched after replay_webhook_delivery or test_webhook_task fails closed.
    const { client: rejectedDeliveryClient } = makeClient(async (body) => {
      if (body.type === "replay_webhook_delivery" || body.type === "test_webhook_task") {
        return { ok: true, value: { webhookDeliveryId: "wh-bad-1" } };
      }
      if (body.type === "list_webhook_deliveries") {
        return {
          ok: true,
          value: {
            webhookDeliveries: [
              makeDeliveryRow({
                id: "wh-bad-1",
                taskId: "r1",
                outcome: "rejected_signature",
                signatureVerified: false,
                error: "Invalid HMAC signature",
              }),
            ],
          },
        };
      }
      return { ok: true, value: {} };
    });
    expect(
      await createHostRoutinesStore(rejectedDeliveryClient).replayWebhookDelivery?.("r1", "d2"),
    ).toMatchObject({
      ok: false,
      code: "error",
      message: "Invalid HMAC signature",
    });
    expect(await createHostRoutinesStore(rejectedDeliveryClient).sendWebhookTestEvent?.("r1")).toMatchObject({
      ok: false,
      code: "error",
      message: "Invalid HMAC signature",
    });

    // Queued replay/test whose follow-up delivery detail is not stored yet succeeds cleanly.
    const { client: asyncQueuedClient } = makeClient(async (body) => {
      if (body.type === "replay_webhook_delivery" || body.type === "test_webhook_task") {
        return { ok: true, value: { webhookDeliveryId: "wh-queued-1" } };
      }
      return { ok: true, value: { webhookDeliveries: [] } };
    });
    expect(await createHostRoutinesStore(asyncQueuedClient).replayWebhookDelivery?.("r1", "d2")).toMatchObject({
      ok: true,
    });
    expect(await createHostRoutinesStore(asyncQueuedClient).sendWebhookTestEvent?.("r1")).toMatchObject({
      ok: true,
    });

    // Lossless schedule serialization for Slack + dedupe + maxDeliveryAgeMinutes + allowChecksWithoutPullRequest.
    const { client: losslessClient, command } = makeClient(async () => ({
      ok: true,
      value: {
        scheduledTask: makeTaskView({
          scheduledTaskId: "task-slack",
          webhookAuth: "slack",
          captureMode: true,
          schedule: {
            type: "webhook",
            signature: {
              header: "X-Slack-Signature",
              prefix: "v0=",
              encoding: "hex",
              required: true,
              secretSet: true,
              secretRef: "sec-slack-1",
            },
            maxDeliveryAgeMinutes: 15,
            dedupe: { replayKey: "{{headers.x-slack-request-id}}", coalesceWindowSeconds: 60 },
            allowChecksWithoutPullRequest: true,
          },
        }),
      },
    }));
    const updated = await createHostRoutinesStore(losslessClient).setWebhookCaptureMode?.("task-slack", true, {
      type: "webhook",
      preset: "slack",
      scheme: "HmacSha256",
      signatureSet: true,
      signatureRequired: true,
      signatureSecretRef: "sec-slack-1",
      signatureHeader: "X-Slack-Signature",
      signaturePrefix: "v0=",
      signatureEncoding: "hex",
      timestampHeader: "X-Slack-Request-Timestamp",
      maxDeliveryAgeMinutes: 15,
      dedupe: { replayKey: "{{headers.x-slack-request-id}}", coalesceWindowSeconds: 60 },
      allowChecksWithoutPullRequest: true,
    });
    expect(updated?.ok).toBe(true);
    expect(command).toHaveBeenCalledWith({
      type: "update_scheduled_task",
      scheduledTaskId: "task-slack",
      schedule: {
        type: "webhook",
        captureMode: true,
        maxDeliveryAgeMinutes: 15,
        dedupe: { replayKey: "{{headers.x-slack-request-id}}", coalesceWindowSeconds: 60 },
        allowChecksWithoutPullRequest: true,
        signature: {
          header: "X-Slack-Signature",
          prefix: "v0=",
          encoding: "hex",
          required: true,
          secretSet: true,
          secretRef: "sec-slack-1",
          scheme: "slack",
        },
      },
    });
  });

  it("rejects negative replay/test acks even with webhookDeliveryId, requires exact (taskId, deliveryId) detail match, and replaces HMAC signing secrets via update_scheduled_task", async () => {
    // 1. Negative acks (accepted:false, queued:false, replayed:false) MUST fail closed BEFORE detail lookup.
    for (const negAck of [
      { webhookDeliveryId: "wh-neg-1", accepted: false },
      { webhookDeliveryId: "wh-neg-2", queued: false } as unknown as NonNullable<CommandResult["value"]>,
      { webhookDeliveryId: "wh-neg-3", replayed: false } as unknown as NonNullable<CommandResult["value"]>,
    ]) {
      const { client, command } = makeClient(async () => ({ ok: true, value: negAck }));
      const store = createHostRoutinesStore(client);
      expect(await store.replayWebhookDelivery?.("r1", "d1")).toMatchObject({ ok: false, code: "error" });
      expect(await store.sendWebhookTestEvent?.("r1")).toMatchObject({ ok: false, code: "error" });
      // Must NOT issue follow-up list_webhook_deliveries detail call after negative ack.
      expect(command).toHaveBeenCalledTimes(2);
    }

    // 2. Detail lookup MUST require exact (taskId, deliveryId) match (never accept a different deliveryId).
    const { client: wrongDeliveryIdClient } = makeClient(async (body) => {
      if (body.type === "list_webhook_deliveries") {
        return {
          ok: true,
          value: {
            webhookDeliveries: [
              makeDeliveryRow({ id: "other-delivery-id", taskId: "r1", body: '{"wrong":true}' }),
            ],
          },
        };
      }
      return { ok: true, value: {} };
    });
    expect(
      await createHostRoutinesStore(wrongDeliveryIdClient).getWebhookDelivery?.("r1", "expected-id"),
    ).toMatchObject({ ok: false, code: "error" });

    // Exact (taskId, deliveryId) match succeeds and returns full body.
    const { client: exactDetailClient } = makeClient(async (body) => {
      if (body.type === "list_webhook_deliveries" && body.deliveryId === "del-exact") {
        return {
          ok: true,
          value: {
            webhookDeliveries: [
              makeDeliveryRow({
                id: "del-exact",
                taskId: "r1",
                body: '{"event_type":"deploy.ok"}',
              }),
            ],
          },
        };
      }
      return { ok: true, value: { webhookDeliveries: [] } };
    });
    expect(
      await createHostRoutinesStore(exactDetailClient).getWebhookDelivery?.("r1", "del-exact"),
    ).toMatchObject({
      ok: true,
      routine: { deliveryId: "del-exact", payloadPreview: '{"event_type":"deploy.ok"}' },
    });

    // 3. replaceWebhookSigningSecret sends write-only schedule.signature.secret via update_scheduled_task (omits captureMode).
    const { client: replaceClient, command: replaceCommand } = makeClient(async () => ({
      ok: true,
      value: {
        scheduledTask: makeTaskView({
          scheduledTaskId: "task-gh",
          webhookAuth: "github",
          webhookSignature: "set",
          schedule: {
            type: "webhook",
            signature: {
              header: "X-Hub-Signature-256",
              prefix: "sha256=",
              encoding: "hex",
              secretSet: true,
            },
          },
        }),
      },
    }));
    const replaceStore = createHostRoutinesStore(replaceClient);
    const replaced = await replaceStore.replaceWebhookSigningSecret?.("task-gh", "new-gh-secret-42", {
      type: "webhook",
      preset: "github",
      scheme: "HmacSha256",
      signatureSet: true,
      signatureHeader: "X-Hub-Signature-256",
      signaturePrefix: "sha256=",
      signatureEncoding: "hex",
      captureMode: true,
    });
    expect(replaced?.ok).toBe(true);
    expect(replaceCommand).toHaveBeenCalledWith({
      type: "update_scheduled_task",
      scheduledTaskId: "task-gh",
      schedule: {
        type: "webhook",
        signature: {
          header: "X-Hub-Signature-256",
          prefix: "sha256=",
          encoding: "hex",
          secretSet: true,
          scheme: "github",
          secret: "new-gh-secret-42",
        },
      },
    });
    // Rejects blank secret, invalid Standard Webhooks base64, and non-signed presets without touching host.
    expect(
      await replaceStore.replaceWebhookSigningSecret?.("task-gh", "   ", {
        type: "webhook",
        preset: "github",
        signatureSet: true,
      }),
    ).toMatchObject({ ok: false, code: "invalid_request" });
    expect(
      await replaceStore.replaceWebhookSigningSecret?.("task-svix", "not-base64!!!", {
        type: "webhook",
        preset: "standard_webhooks",
        signatureSet: true,
      }),
    ).toMatchObject({ ok: false, code: "invalid_request" });
    expect(
      await replaceStore.replaceWebhookSigningSecret?.("task-url", "some-secret", {
        type: "webhook",
        preset: "simple_url",
        scheme: "BearerOrPathSecret",
        signatureSet: false,
      }),
    ).toMatchObject({ ok: false, code: "invalid_request" });
  });
});
