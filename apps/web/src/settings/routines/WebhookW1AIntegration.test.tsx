// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ScheduledTaskView, ScheduledTaskWebhookDelivery } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import type { CommandBody, CommandResult } from "../../host/wire.ts";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import { RoutinesSettingsMain } from "../RoutinesSettingsPage.tsx";
import { createHostRoutinesStore } from "./hostAdapter.ts";
import { ROUTINE_RUNNING_REFRESH_MS } from "./useRoutinesController.ts";
import { generateWebhookSigningSecret } from "./webhookHostCodec.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

function makeTaskView(overrides: Partial<ScheduledTaskView> = {}): ScheduledTaskView {
  return {
    routineMode: null,
    scheduledTaskId: "sched-1",
    title: "W1-A Webhook",
    prompt: "Handle {{body}}",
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
    taskId: "sched-1",
    receivedAt: "2026-12-18T12:00:00.000Z",
    method: "POST",
    contentType: "application/json",
    bodyBytes: 42,
    outcome: "accepted",
    signatureVerified: true,
    pendingWindow: null,
    firingAccepted: true,
    missingFields: [],
    error: null,
    ...overrides,
  };
}

function setNativeValue(element: HTMLInputElement | HTMLTextAreaElement, value: string): void {
  const proto =
    element instanceof HTMLTextAreaElement
      ? HTMLTextAreaElement.prototype
      : HTMLInputElement.prototype;
  const descriptor = Object.getOwnPropertyDescriptor(proto, "value");
  descriptor?.set?.call(element, value);
  element.dispatchEvent(new Event("input", { bubbles: true }));
  element.dispatchEvent(new Event("change", { bubbles: true }));
}

async function flush(): Promise<void> {
  await act(async () => {
    for (let i = 0; i < 8; i += 1) await Promise.resolve();
  });
}

function makeHostClient(
  handler: (body: CommandBody) => Promise<Omit<CommandResult, "type" | "reqId">>,
) {
  const command = vi.fn(async (body: CommandBody): Promise<CommandResult> => {
    const res = await handler(body);
    return { type: "command_result", reqId: "req-1", ...res };
  });
  const client = {
    getSnapshot: () => ({ connection: "open" as const }),
    command,
  } as unknown as HostClient;
  return { client, command };
}

async function mountWithHost(client: HostClient): Promise<HTMLDivElement> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root: Root = createRoot(container);
  const store = createHostRoutinesStore(client);
  await act(async () => {
    root.render(<RoutinesSettingsMain store={store} />);
  });
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  await flush();
  return container;
}

describe("W1-A real wire contract end-to-end UI integration", () => {
  it("hydrates captured sample via deliveryId detail fetch on armed -> disarmed transition and hydrates body-less drawer rows on payload expand", async () => {
    vi.useFakeTimers();
    let captureMode = true;
    const { client, command } = makeHostClient(async (body) => {
      if (body.type === "list_scheduled_tasks") {
        return {
          ok: true,
          value: {
            scheduledTasks: [
              makeTaskView({
                scheduledTaskId: "sched-cap",
                title: "Capture Routine",
                webhookAuth: "url_token",
                webhookPath: "/v1/hooks/sched-cap/tok_cap_1234",
                captureMode,
              }),
            ],
          },
        };
      }
      if (body.type === "list_webhook_deliveries" && body.scheduledTaskId === "sched-cap") {
        if (body.deliveryId === "whdel-cap-1") {
          // Detail mode: includes full request body and headers (W1-A store.rs:1297-1320).
          return {
            ok: true,
            value: {
              webhookDeliveries: [
                makeDeliveryRow({
                  id: "whdel-cap-1",
                  taskId: "sched-cap",
                  outcome: "captured",
                  signatureVerified: true,
                  headers: { "content-type": "application/json" },
                  body: '{"event_type":"deploy.finished","sha":"abc123"}',
                }),
              ],
            },
          };
        }
        // List mode: intentionally omits body (W1-A store.rs:1359-1366).
        return {
          ok: true,
          value: {
            webhookDeliveries: captureMode
              ? []
              : [
                  makeDeliveryRow({
                    id: "whdel-cap-1",
                    taskId: "sched-cap",
                    outcome: "captured",
                    signatureVerified: true,
                    bodyBytes: 46,
                  }),
                ],
          },
        };
      }
      return { ok: true, value: {} };
    });

    const container = await mountWithHost(client);
    // While armed (captureMode: true), shows waiting message.
    expect(container.textContent).toContain("Waiting for a verified webhook request to capture.");

    // Simulate external webhook arriving on host: capture auto-disarms to false and stores captured delivery.
    captureMode = false;
    await act(async () => {
      vi.advanceTimersByTime(ROUTINE_RUNNING_REFRESH_MS);
    });
    await flush();

    // Armed -> disarmed triggered list + detail-by-deliveryId fetch and rendered full captured payload!
    expect(command).toHaveBeenCalledWith({
      type: "list_webhook_deliveries",
      scheduledTaskId: "sched-cap",
      deliveryId: "whdel-cap-1",
    });
    const sampleBox = container.querySelector('[data-webhook-captured-sample="sched-cap"]');
    expect(sampleBox?.textContent).toContain("Verified");
    expect(sampleBox?.textContent).toContain("deploy.finished");
    expect(sampleBox?.textContent).toContain('"sha": "abc123"');

    // Open Recent Deliveries drawer: list mode returns body-less summary (bodyBytes: 46),
    // drawer shows "Show payload", clicking it fetches detail by deliveryId and displays the body.
    command.mockClear();
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-webhook-deliveries-toggle]")?.click();
    });
    await flush();
    expect(command).toHaveBeenCalledWith({
      type: "list_webhook_deliveries",
      scheduledTaskId: "sched-cap",
    });
    const toggleBtn = container.querySelector<HTMLButtonElement>(
      '[data-webhook-payload-toggle="whdel-cap-1"]',
    );
    expect(toggleBtn).not.toBeNull();
    expect(container.querySelector("[data-webhook-deliveries-drawer]")?.textContent).not.toContain(
      "No payload captured",
    );

    await act(async () => {
      toggleBtn?.click();
    });
    await flush();
    expect(command).toHaveBeenCalledWith({
      type: "list_webhook_deliveries",
      scheduledTaskId: "sched-cap",
      deliveryId: "whdel-cap-1",
    });
    expect(container.querySelector('[data-webhook-delivery-id="whdel-cap-1"]')?.textContent).toContain(
      '"event_type":"deploy.finished"',
    );
  });

  it("sends write-only schedule.signature.secret on signed create and separates Rotate token vs Replace signing secret", async () => {
    const tasks: ScheduledTaskView[] = [
      makeTaskView({
        scheduledTaskId: "sched-url",
        title: "URL Hook",
        webhookAuth: "url_token",
        webhookPath: "/v1/hooks/sched-url/tok_old_1111",
      }),
      makeTaskView({
        scheduledTaskId: "sched-gh",
        title: "GitHub Hook",
        webhookAuth: "github",
        webhookPath: "/v1/hooks/sched-gh/tok_ignored",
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
    ];

    const { client, command } = makeHostClient(async (body) => {
      if (body.type === "list_scheduled_tasks") {
        return { ok: true, value: { scheduledTasks: [...tasks] } };
      }
      if (body.type === "list_webhook_deliveries") {
        return { ok: true, value: { webhookDeliveries: [] } };
      }
      if (body.type === "create_scheduled_task") {
        const created = makeTaskView({
          scheduledTaskId: "sched-created",
          title: body.title ?? "Created Webhook",
          prompt: body.prompt,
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
        });
        tasks.unshift(created);
        return { ok: true, value: { scheduledTask: created } };
      }
      if (body.type === "rotate_webhook_token") {
        return {
          ok: true,
          value: {
            scheduledTask: makeTaskView({
              scheduledTaskId: "sched-url",
              title: "URL Hook",
              webhookAuth: "url_token",
              webhookPath: "/v1/hooks/sched-url/tok_new_2222",
            }),
          },
        };
      }
      if (body.type === "update_scheduled_task") {
        return {
          ok: true,
          value: {
            scheduledTask: makeTaskView({
              scheduledTaskId: "sched-gh",
              title: "GitHub Hook",
              webhookAuth: "github",
              webhookPath: "/v1/hooks/sched-gh/tok_ignored",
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
        };
      }
      return { ok: true, value: {} };
    });

    const container = await mountWithHost(client);

    // 1. Token routine uses rotate_webhook_token ("Rotate token").
    const urlCard = container.querySelector<HTMLElement>('[data-routine-row="sched-url"]');
    expect(urlCard?.querySelector("[data-webhook-rotate-token]")).not.toBeNull();
    expect(urlCard?.querySelector("[data-webhook-replace-secret]")).toBeNull();
    await act(async () => {
      urlCard?.querySelector<HTMLButtonElement>("[data-webhook-rotate-token]")?.click();
    });
    await act(async () => {
      urlCard?.querySelector<HTMLButtonElement>("[data-webhook-rotate-confirm-btn]")?.click();
    });
    await flush();
    expect(command).toHaveBeenCalledWith({
      type: "rotate_webhook_token",
      scheduledTaskId: "sched-url",
    });
    expect(urlCard?.querySelector('[data-webhook-bearer-preview="sched-url"]')?.textContent).toBe(
      "Authorization: Bearer ••••••••2222",
    );

    // 2. Signed GitHub routine uses update_scheduled_task ("Replace signing secret"), NEVER rotate_webhook_token.
    const ghCard = container.querySelector<HTMLElement>('[data-routine-row="sched-gh"]');
    expect(ghCard?.querySelector("[data-webhook-replace-secret]")).not.toBeNull();
    expect(ghCard?.querySelector("[data-webhook-rotate-token]")).toBeNull();
    command.mockClear();
    await act(async () => {
      ghCard?.querySelector<HTMLButtonElement>("[data-webhook-replace-secret]")?.click();
    });
    const replaceInput = ghCard?.querySelector<HTMLInputElement>("[data-webhook-replace-secret-input]");
    await act(async () => {
      if (replaceInput) setNativeValue(replaceInput, "gh_secret_rotated_write_only");
    });
    await act(async () => {
      ghCard?.querySelector<HTMLButtonElement>("[data-webhook-replace-secret-save]")?.click();
    });
    await flush();
    expect(command).toHaveBeenCalledWith({
      type: "update_scheduled_task",
      scheduledTaskId: "sched-gh",
      schedule: {
        type: "webhook",
        signature: {
          header: "X-Hub-Signature-256",
          prefix: "sha256=",
          encoding: "hex",
          secretSet: true,
          scheme: "github",
          secret: "gh_secret_rotated_write_only",
        },
      },
    });
    expect(command).not.toHaveBeenCalledWith(expect.objectContaining({ type: "rotate_webhook_token" }));
    expect(ghCard?.querySelector("[data-webhook-replace-secret-form]")).toBeNull();

    // 3. Create flow: GitHub preset requires secret, generates secret on click, sends schedule.signature.secret.
    command.mockClear();
    await act(async () => {
      [...container.querySelectorAll<HTMLButtonElement>("button")]
        .find((b) => b.textContent?.trim() === "Create routine")
        ?.click();
    });
    await act(async () => {
      [...container.querySelectorAll<HTMLButtonElement>('button[role="radio"]')]
        .find((b) => b.textContent?.trim() === "Webhook")
        ?.click();
    });
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-webhook-preset="github"]')?.click();
    });
    const titleInput = container.querySelector<HTMLInputElement>('input[name="routineTitle"]');
    const promptInput = container.querySelector<HTMLTextAreaElement>('textarea[name="routinePrompt"]');
    await act(async () => {
      if (titleInput) setNativeValue(titleInput, "Release hook");
      if (promptInput) setNativeValue(promptInput, "Deploy {{body}}");
    });
    // Submit without secret -> refused client-side!
    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[type="submit"]')?.click();
    });
    expect(command).not.toHaveBeenCalled();

    // Click Generate -> populates write-only secret and submits cleanly.
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-webhook-generate-secret]")?.click();
    });
    const generatedSecret =
      container.querySelector<HTMLInputElement>("[data-webhook-signing-secret-input]")?.value ?? "";
    expect(generatedSecret.startsWith("whsec_")).toBe(true);
    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[type="submit"]')?.click();
    });
    await flush();
    expect(command).toHaveBeenCalledWith(
      expect.objectContaining({
        type: "create_scheduled_task",
        title: "Release hook",
        schedule: expect.objectContaining({
          type: "webhook",
          signature: expect.objectContaining({
            header: "X-Hub-Signature-256",
            scheme: "github",
            secret: generatedSecret,
          }),
        }),
      }),
    );
  });

  it("fails closed when Web Crypto getRandomValues is unavailable without Math.random fallback and keeps manual entry working", async () => {
    const randomSpy = vi.spyOn(Math, "random");
    vi.stubGlobal("crypto", {});

    expect(generateWebhookSigningSecret("github")).toBeNull();
    expect(generateWebhookSigningSecret("standard_webhooks")).toBeNull();
    expect(randomSpy).not.toHaveBeenCalled();

    const throwingCrypto = {
      getRandomValues: () => {
        throw new Error("entropy unavailable");
      },
    };
    vi.stubGlobal("crypto", throwingCrypto);
    expect(generateWebhookSigningSecret("slack")).toBeNull();
    expect(randomSpy).not.toHaveBeenCalled();

    const initialTask = makeTaskView({
      scheduledTaskId: "sched-gh-nocrypto",
      title: "GitHub NoCrypto",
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
    });
    const tasks: ScheduledTaskView[] = [initialTask];

    const { client, command } = makeHostClient(async (body) => {
      if (body.type === "list_scheduled_tasks") {
        return { ok: true, value: { scheduledTasks: [...tasks] } };
      }
      if (body.type === "list_webhook_deliveries") {
        return { ok: true, value: { webhookDeliveries: [] } };
      }
      if (body.type === "update_scheduled_task") {
        return { ok: true, value: { scheduledTask: initialTask } };
      }
      if (body.type === "create_scheduled_task") {
        const created = makeTaskView({
          scheduledTaskId: "sched-manual-created",
          title: body.title ?? "Manual Hook",
          prompt: body.prompt,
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
        });
        tasks.unshift(created);
        return { ok: true, value: { scheduledTask: created } };
      }
      return { ok: false, error: { code: "internal", message: body.type, reason: body.type, retryable: false } };
    });

    const container = await mountWithHost(client);

    // 1. Replace signing secret flow: Generate fails closed with localized error, manual save succeeds.
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-webhook-replace-secret]")?.click();
    });
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-webhook-replace-secret-generate]")?.click();
    });
    const replaceInput = container.querySelector<HTMLInputElement>(
      "[data-webhook-replace-secret-input]",
    );
    expect(replaceInput?.value).toBe("");
    expect(container.textContent).toContain(
      "Secure random generator is unavailable in this browser. Paste a signing secret manually.",
    );
    expect(randomSpy).not.toHaveBeenCalled();

    command.mockClear();
    await act(async () => {
      if (replaceInput) setNativeValue(replaceInput, "manual_replace_secret_987");
    });
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-webhook-replace-secret-save]")?.click();
    });
    await flush();
    expect(command).toHaveBeenCalledWith(
      expect.objectContaining({
        type: "update_scheduled_task",
        scheduledTaskId: "sched-gh-nocrypto",
      }),
    );

    // 2. Create flow: Generate fails closed with localized error, manual secret create succeeds.
    command.mockClear();
    await act(async () => {
      [...container.querySelectorAll<HTMLButtonElement>("button")]
        .find((b) => b.textContent?.trim() === "Create routine")
        ?.click();
    });
    await act(async () => {
      [...container.querySelectorAll<HTMLButtonElement>('button[role="radio"]')]
        .find((b) => b.textContent?.trim() === "Webhook")
        ?.click();
    });
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-webhook-preset="github"]')?.click();
    });
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-webhook-generate-secret]")?.click();
    });
    const createSecretInput = container.querySelector<HTMLInputElement>(
      "[data-webhook-signing-secret-input]",
    );
    expect(createSecretInput?.value).toBe("");
    expect(container.textContent).toContain(
      "Secure random generator is unavailable in this browser. Paste a signing secret manually.",
    );
    expect(randomSpy).not.toHaveBeenCalled();

    const titleInput = container.querySelector<HTMLInputElement>('input[name="routineTitle"]');
    const promptInput = container.querySelector<HTMLTextAreaElement>('textarea[name="routinePrompt"]');
    await act(async () => {
      if (titleInput) setNativeValue(titleInput, "Manual Signed Hook");
      if (promptInput) setNativeValue(promptInput, "Run {{body}}");
      if (createSecretInput) setNativeValue(createSecretInput, "manual_create_secret_456");
    });
    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[type="submit"]')?.click();
    });
    await flush();
    expect(command).toHaveBeenCalledWith(
      expect.objectContaining({
        type: "create_scheduled_task",
        schedule: expect.objectContaining({
          type: "webhook",
          signature: expect.objectContaining({
            secret: "manual_create_secret_456",
          }),
        }),
      }),
    );
  });

  it("clears the draft signing secret on any preset change including signed-to-signed transitions", async () => {
    const { client } = makeHostClient(async (body) => {
      if (body.type === "list_scheduled_tasks") {
        return { ok: true, value: { scheduledTasks: [] } };
      }
      if (body.type === "list_webhook_deliveries") {
        return { ok: true, value: { webhookDeliveries: [] } };
      }
      return { ok: false, error: { code: "internal", message: body.type, reason: body.type, retryable: false } };
    });

    const container = await mountWithHost(client);

    await act(async () => {
      [...container.querySelectorAll<HTMLButtonElement>("button")]
        .find((b) => b.textContent?.trim() === "Create routine")
        ?.click();
    });
    await act(async () => {
      [...container.querySelectorAll<HTMLButtonElement>('button[role="radio"]')]
        .find((b) => b.textContent?.trim() === "Webhook")
        ?.click();
    });

    // GitHub -> Generate -> switch to Slack (signed -> signed) must clear draft secret.
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-webhook-preset="github"]')?.click();
    });
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-webhook-generate-secret]")?.click();
    });
    const secretInput = () =>
      container.querySelector<HTMLInputElement>("[data-webhook-signing-secret-input]");
    expect((secretInput()?.value ?? "").startsWith("whsec_")).toBe(true);

    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-webhook-preset="slack"]')?.click();
    });
    expect(secretInput()?.value).toBe("");

    // Slack -> Generate -> switch to Standard Webhooks (signed -> signed) must also clear draft secret.
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-webhook-generate-secret]")?.click();
    });
    expect((secretInput()?.value ?? "").startsWith("whsec_")).toBe(true);
    await act(async () => {
      container
        .querySelector<HTMLButtonElement>('[data-webhook-preset="standard_webhooks"]')
        ?.click();
    });
    expect(secretInput()?.value).toBe("");
  });

  it("invalidates slow older capture detail fetches on armed-to-disarmed transition and hydrates the new deliveryId", async () => {
    vi.useFakeTimers();
    let captureArmed = true;
    const oldDeliverySummary = makeDeliveryRow({
      id: "del-old",
      taskId: "sched-race",
      outcome: "captured",
      receivedAt: "2026-12-18T12:00:00.000Z",
      bodyBytes: 42,
    });
    const newDeliverySummary = makeDeliveryRow({
      id: "del-new",
      taskId: "sched-race",
      outcome: "captured",
      receivedAt: "2026-12-18T12:01:00.000Z",
      bodyBytes: 48,
    });
    const oldDeliveryFull = makeDeliveryRow({
      ...oldDeliverySummary,
      body: JSON.stringify({ event_type: "deploy.stale", version: "v1" }),
    });
    const newDeliveryFull = makeDeliveryRow({
      ...newDeliverySummary,
      body: JSON.stringify({ event_type: "deploy.fresh", version: "v2" }),
    });

    let resolveOldDetail: ((result: Omit<CommandResult, "type" | "reqId">) => void) | null = null;
    const detailIdsRequested: string[] = [];

    const { client } = makeHostClient(async (body) => {
      if (body.type === "list_scheduled_tasks") {
        return {
          ok: true,
          value: {
            scheduledTasks: [
              makeTaskView({
                scheduledTaskId: "sched-race",
                title: "Capture Race Hook",
                captureMode: captureArmed,
                schedule: { type: "webhook", captureMode: captureArmed },
              }),
            ],
          },
        };
      }
      if (body.type === "list_webhook_deliveries") {
        if (body.deliveryId) {
          detailIdsRequested.push(body.deliveryId);
          if (body.deliveryId === "del-old") {
            return await new Promise<Omit<CommandResult, "type" | "reqId">>((resolve) => {
              resolveOldDetail = resolve;
            });
          }
          if (body.deliveryId === "del-new") {
            return { ok: true, value: { webhookDeliveries: [newDeliveryFull] } };
          }
        }
        return {
          ok: true,
          value: {
            webhookDeliveries: captureArmed
              ? [oldDeliverySummary]
              : [newDeliverySummary, oldDeliverySummary],
          },
        };
      }
      return { ok: false, error: { code: "internal", message: body.type, reason: body.type, retryable: false } };
    });

    const container = await mountWithHost(client);

    // Initial load started del-old detail fetch which is still pending.
    expect(detailIdsRequested).toEqual(["del-old"]);
    expect(resolveOldDetail).not.toBeNull();

    // External webhook triggers capture auto-disarm -> next poll sees captureMode: false.
    captureArmed = false;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(ROUTINE_RUNNING_REFRESH_MS);
    });
    await flush();

    // Disarm MUST NOT be suppressed by pending del-old; it immediately queries del-new and displays v2.
    expect(detailIdsRequested).toEqual(["del-old", "del-new"]);
    const samplePreview = () =>
      container.querySelector<HTMLElement>("[data-webhook-captured-sample]")?.textContent ?? "";
    expect(samplePreview()).toContain("deploy.fresh");
    expect(samplePreview()).toContain("v2");
    expect(samplePreview()).not.toContain("deploy.stale");

    // Releasing the slow del-old detail AFTER del-new MUST NOT overwrite the newer sample!
    await act(async () => {
      resolveOldDetail?.({ ok: true, value: { webhookDeliveries: [oldDeliveryFull] } });
    });
    await flush();
    expect(samplePreview()).toContain("deploy.fresh");
    expect(samplePreview()).toContain("v2");
    expect(samplePreview()).not.toContain("deploy.stale");
  });

  it("treats real W1-A owner whtest-/whreplay- deliveries with signatureVerified:false honestly while keeping external unverified rows failed", async () => {
    const ownerTestRow = makeDeliveryRow({
      id: "whtest-live-1",
      taskId: "sched-owner",
      outcome: "accepted",
      signatureVerified: false,
      firingAccepted: true,
      headers: { "x-goat-test": "1", "content-type": "application/json" },
      body: JSON.stringify({ event_type: "owner.ping" }),
    });
    const ownerReplayRow = makeDeliveryRow({
      id: "whreplay-live-2",
      taskId: "sched-owner",
      outcome: "accepted",
      signatureVerified: false,
      firingAccepted: true,
      headers: { "x-goat-replay-of": "whtest-live-1" },
      body: JSON.stringify({ event_type: "owner.ping" }),
    });
    const ownerCapturedSummary = makeDeliveryRow({
      id: "whtest-cap-3",
      taskId: "sched-owner",
      outcome: "captured",
      signatureVerified: false,
      firingAccepted: false,
      bodyBytes: 36,
    });
    const ownerCapturedFull = makeDeliveryRow({
      ...ownerCapturedSummary,
      body: JSON.stringify({ event_type: "owner.sample", ok: true }),
    });
    const externalUnverifiedRow = makeDeliveryRow({
      id: "whdel-bad-4",
      taskId: "sched-owner",
      outcome: "rejected_signature",
      signatureVerified: false,
      firingAccepted: false,
    });
    let replayQueued = false;

    const { client } = makeHostClient(async (body) => {
      if (body.type === "list_scheduled_tasks") {
        return {
          ok: true,
          value: {
            scheduledTasks: [
              makeTaskView({
                scheduledTaskId: "sched-owner",
                title: "Owner Flow Hook",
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
            ],
          },
        };
      }
      if (body.type === "test_webhook_task") {
        return { ok: true, value: { webhookDeliveryId: "whtest-live-1" } };
      }
      if (body.type === "replay_webhook_delivery") {
        replayQueued = true;
        return { ok: true, value: { webhookDeliveryId: "whreplay-live-2" } };
      }
      if (body.type === "list_webhook_deliveries") {
        if (body.deliveryId === "whtest-live-1") {
          return { ok: true, value: { webhookDeliveries: [ownerTestRow] } };
        }
        if (body.deliveryId === "whreplay-live-2") {
          return { ok: true, value: { webhookDeliveries: [ownerReplayRow] } };
        }
        if (body.deliveryId === "whtest-cap-3") {
          return { ok: true, value: { webhookDeliveries: [ownerCapturedFull] } };
        }
        return {
          ok: true,
          value: {
            webhookDeliveries: replayQueued
              ? [ownerReplayRow, ownerTestRow, ownerCapturedSummary, externalUnverifiedRow]
              : [ownerTestRow, ownerCapturedSummary, externalUnverifiedRow],
          },
        };
      }
      return { ok: false, error: { code: "internal", message: body.type, reason: body.type, retryable: false } };
    });

    const container = await mountWithHost(client);

    // 1. Captured owner sample (whtest-cap-3 with signatureVerified:false) is preserved and labeled honestly (NOT "Verified").
    const sampleEl = container.querySelector<HTMLElement>("[data-webhook-captured-sample]");
    expect(sampleEl?.textContent).toContain("owner.sample");
    expect(sampleEl?.textContent).toContain("Captured sample payload");
    expect(sampleEl?.textContent).toContain("Owner test");
    expect(sampleEl?.textContent).not.toContain("Verified sample payload");

    // 2. Send test event -> W1-A returns whtest-live-1 (signatureVerified:false, accepted) -> succeeds honestly (NOT "verified").
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-webhook-test-event]")?.click();
    });
    await flush();
    expect(container.textContent).toContain(
      "Test event queued from host (owner request; sender signature not checked).",
    );
    expect(container.textContent).not.toContain("Test event delivered and verified.");

    // 3. Open Recent Deliveries drawer -> owner rows show Owner test / Captured (0-LLM)+Owner test; external unverified shows Failed.
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-webhook-deliveries-toggle]")?.click();
    });
    await flush();
    const testItem = container.querySelector<HTMLElement>('[data-webhook-delivery-id="whtest-live-1"]');
    expect(testItem?.textContent).toContain("Owner test");
    expect(testItem?.textContent).not.toContain("Verified");
    expect(testItem?.textContent).not.toContain("Failed");

    const capItem = container.querySelector<HTMLElement>('[data-webhook-delivery-id="whtest-cap-3"]');
    expect(capItem?.textContent).toContain("Captured (0-LLM)");
    expect(capItem?.textContent).toContain("Owner test");

    const badExternal = container.querySelector<HTMLElement>('[data-webhook-delivery-id="whdel-bad-4"]');
    expect(badExternal?.textContent).toContain("Failed");

    // 4. Replay on whtest-live-1 -> W1-A returns whreplay-live-2 (signatureVerified:false, accepted) -> succeeds cleanly and shows Owner replay.
    await act(async () => {
      [...(testItem?.querySelectorAll<HTMLButtonElement>("button") ?? [])]
        .find((b) => b.textContent?.trim() === "Replay")
        ?.click();
    });
    await flush();
    expect(testItem?.textContent).toContain("Delivery queued for replay.");
    await act(async () => {
      [...container.querySelectorAll<HTMLButtonElement>("button")]
        .find((b) => b.textContent?.includes("Refresh"))
        ?.click();
    });
    await flush();
    const replayItem = container.querySelector<HTMLElement>('[data-webhook-delivery-id="whreplay-live-2"]');
    expect(replayItem?.textContent).toContain("Owner replay");
    expect(replayItem?.textContent).not.toContain("Verified");
    expect(replayItem?.textContent).not.toContain("Failed");
  });
});
