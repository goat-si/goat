// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import { RoutinesSettingsMain } from "../RoutinesSettingsPage.tsx";
import { ROUTINES_GLOBAL_SETTINGS_STORAGE_KEY } from "./globalSettings.ts";
import type {
  CreateRoutineInput,
  RoutineBotOption,
  RoutineEntry,
  RoutineWebhookSchedule,
  RoutinesListResult,
  RoutinesMutationResult,
  RoutinesStorePort,
  WebhookDeliveriesListResult,
} from "./types.ts";
import type {
  WebhookDeliveryRecord,
  WebhookSecretRotateResult,
  WebhookTestEventResult,
} from "./webhookPresets.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  document.body.innerHTML = "";
  document.documentElement.lang = "en";
  localStorage.removeItem(ROUTINES_GLOBAL_SETTINGS_STORAGE_KEY);
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

function setNativeValue(
  el: HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement,
  value: string,
): void {
  const proto =
    el instanceof HTMLTextAreaElement
      ? HTMLTextAreaElement.prototype
      : el instanceof HTMLSelectElement
        ? HTMLSelectElement.prototype
        : HTMLInputElement.prototype;
  Object.getOwnPropertyDescriptor(proto, "value")?.set?.call(el, value);
  el.dispatchEvent(new Event("input", { bubbles: true }));
  el.dispatchEvent(new Event("change", { bubbles: true }));
}

async function flush(): Promise<void> {
  await act(async () => {
    for (let i = 0; i < 6; i += 1) await Promise.resolve();
  });
}

async function click(el: HTMLElement | null | undefined): Promise<void> {
  await act(async () => {
    el?.click();
  });
}

async function clickSel(root: ParentNode, selector: string): Promise<void> {
  await click(root.querySelector<HTMLElement>(selector));
}

async function fill(
  el: HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement | null | undefined,
  value: string,
): Promise<void> {
  await act(async () => {
    if (el) setNativeValue(el, value);
  });
}

function findButton(root: ParentNode, label: string): HTMLButtonElement | undefined {
  return [...root.querySelectorAll<HTMLButtonElement>("button")].find(
    (btn) => btn.textContent?.trim() === label,
  );
}

function makeDelivery(overrides: Partial<WebhookDeliveryRecord> = {}): WebhookDeliveryRecord {
  return {
    deliveryId: "del-1",
    receivedAt: "2026-12-18T10:00:00.000Z",
    status: "verified",
    ok: true,
    reason: null,
    payloadPreview: null,
    eventType: null,
    replayedFromDeliveryId: null,
    runThreadId: null,
    ...overrides,
  };
}

function makeWebhookRoutine(overrides: Partial<RoutineEntry> = {}): RoutineEntry {
  return {
    id: "rt-wh-1",
    title: "Production deploy hook",
    prompt: "Handle this webhook:\n{{body}}",
    enabled: true,
    schedule: {
      type: "webhook",
      preset: "github",
      scheme: "HmacSha256",
      signatureSet: true,
      signatureHeader: "X-Hub-Signature-256",
      signaturePrefix: "sha256=",
      signatureEncoding: "hex",
      webhookUrl: "https://hooks.goat.example/v1/wh_prod_01",
      secret: "whsec_live_1234567890abcd",
      secretPreview: "••••••••abcd",
      bearerToken: "tok_bearer_99887766",
      filters: [{ path: "body.event_type", op: "equals", value: "deployment.failed" }],
      captureMode: false,
      capturedSample: null,
    },
    nextRunAt: null,
    lastRunAt: "2026-12-18T08:30:00.000Z",
    lastRunStatus: "succeeded",
    lastRunError: null,
    lastRunThreadId: "thr-last-1",
    notificationPolicy: "all_runs",
    projectTitle: "Core workspace",
    createdBy: "user",
    createdByThreadId: null,
    createdByThreadTitle: null,
    createdAt: "2026-12-18T08:00:00.000Z",
    boundThreadId: null,
    ...overrides,
  };
}

function makeWebhookStore(initial: readonly RoutineEntry[], overrides: Partial<RoutinesStorePort> = {}) {
  let routines = [...initial];
  const createSpy = vi.fn(async (input: CreateRoutineInput): Promise<RoutinesMutationResult<RoutineEntry>> => {
    const created = makeWebhookRoutine({
      id: `rt-new-${routines.length + 1}`,
      title: input.title,
      prompt: input.prompt,
      schedule: input.schedule,
      notificationPolicy: input.notificationPolicy,
    });
    routines = [created, ...routines];
    return { ok: true, routine: created };
  });
  const rotateSpy = vi.fn(
    async (): Promise<RoutinesMutationResult<WebhookSecretRotateResult>> => ({
      ok: true,
      routine: {
        secret: "whsec_rotated_new_9999",
        secretPreview: "••••••••9999",
        bearerToken: "tok_rotated_9999",
        webhookUrl: "https://hooks.goat.example/v1/wh_prod_02",
        rotatedAt: "2026-12-18T10:15:00.000Z",
      },
    }),
  );
  const captureSpy = vi.fn(async (id: string, captureMode: boolean): Promise<RoutinesMutationResult<RoutineEntry>> => {
    const found = routines.find((item) => item.id === id);
    if (!found || found.schedule.type !== "webhook") return { ok: false, message: "Not found" };
    const updated: RoutineEntry = { ...found, schedule: { ...found.schedule, captureMode } };
    routines = routines.map((item) => (item.id === id ? updated : item));
    return { ok: true, routine: updated };
  });
  const testEventSpy = vi.fn(
    async (): Promise<RoutinesMutationResult<WebhookTestEventResult>> => ({
      ok: true,
      routine: {
        ok: true,
        message: "Test event delivered and verified.",
        delivery: makeDelivery({
          deliveryId: "del-test-99",
          receivedAt: "2026-12-18T10:16:00.000Z",
          status: "captured",
          reason: "Captured sample without LLM turn",
          payloadPreview: '{"event_type":"deployment.failed","service":"api"}',
          eventType: "deployment.failed",
        }),
        capturedSample: {
          receivedAt: "2026-12-18T10:16:00.000Z",
          verified: true,
          reason: null,
          eventType: "deployment.failed",
          headers: { "x-hub-signature-256": "sha256=ok" },
          payload: '{"event_type":"deployment.failed","service":"api"}',
        },
      },
    }),
  );
  const deliveriesSpy = vi.fn(
    async (): Promise<WebhookDeliveriesListResult> => ({
      ok: true,
      deliveries: [
        makeDelivery({
          deliveryId: "del-1",
          reason: "Verified GitHub HMAC-SHA256",
          payloadPreview: '{"event_type":"deployment.failed","env":"prod"}',
          eventType: "deployment.failed",
          runThreadId: "thr-run-1",
        }),
        makeDelivery({
          deliveryId: "del-2",
          receivedAt: "2026-12-18T09:45:00.000Z",
          status: "failed",
          ok: false,
          reason: "Signature mismatch",
          payloadPreview: '{"event_type":"deployment.failed","env":"staging"}',
          eventType: "deployment.failed",
        }),
      ],
    }),
  );
  const replaySpy = vi.fn(
    async (_id: string, deliveryId: string): Promise<RoutinesMutationResult<WebhookDeliveryRecord>> => ({
      ok: true,
      routine: makeDelivery({
        deliveryId: `replay-${deliveryId}`,
        receivedAt: "2026-12-18T10:20:00.000Z",
        reason: `Replayed ${deliveryId}`,
        payloadPreview: '{"event_type":"deployment.failed","env":"staging"}',
        eventType: "deployment.failed",
        replayedFromDeliveryId: deliveryId,
      }),
    }),
  );
  const replaceSecretSpy = vi.fn(async (id: string): Promise<RoutinesMutationResult<RoutineEntry>> => {
    const target = routines.find((item) => item.id === id) ?? makeWebhookRoutine({ id });
    return {
      ok: true,
      routine: {
        ...target,
        schedule:
          target.schedule.type === "webhook"
            ? { ...target.schedule, signatureSet: true, secret: null, secretPreview: null }
            : target.schedule,
      },
    };
  });
  const okEmpty = vi.fn(async (): Promise<RoutinesMutationResult<RoutineEntry>> => ({ ok: true }));
  const store: RoutinesStorePort = {
    listRoutines: overrides.listRoutines ?? vi.fn(async (): Promise<RoutinesListResult> => ({ ok: true, routines: [...routines] })),
    createRoutine: overrides.createRoutine ?? createSpy,
    updateRoutine: overrides.updateRoutine ?? okEmpty,
    setRoutineEnabled: overrides.setRoutineEnabled ?? okEmpty,
    runRoutineNow: overrides.runRoutineNow ?? okEmpty,
    deleteRoutine: overrides.deleteRoutine ?? vi.fn(async (): Promise<RoutinesMutationResult> => ({ ok: true })),
    rotateWebhookSecret: overrides.rotateWebhookSecret ?? rotateSpy,
    replaceWebhookSigningSecret: overrides.replaceWebhookSigningSecret ?? replaceSecretSpy,
    setWebhookCaptureMode: overrides.setWebhookCaptureMode ?? captureSpy,
    sendWebhookTestEvent: overrides.sendWebhookTestEvent ?? testEventSpy,
    listWebhookDeliveries: overrides.listWebhookDeliveries ?? deliveriesSpy,
    ...(overrides.getWebhookDelivery ? { getWebhookDelivery: overrides.getWebhookDelivery } : {}),
    replayWebhookDelivery: overrides.replayWebhookDelivery ?? replaySpy,
  };
  return { store, createSpy, rotateSpy, replaceSecretSpy, captureSpy, testEventSpy, deliveriesSpy, replaySpy };
}

async function mountPage(
  store: RoutinesStorePort,
  options?: { readonly onOpenThread?: (id: string) => void; readonly bots?: readonly RoutineBotOption[] },
) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root: Root = createRoot(container);
  await act(async () => {
    root.render(
      <RoutinesSettingsMain
        store={store}
        {...(options?.onOpenThread ? { onOpenThread: options.onOpenThread } : {})}
        {...(options?.bots ? { bots: options.bots } : {})}
      />,
    );
  });
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  await flush();
  return container;
}

describe("Webhook presets, filter builder, controls, capture mode, and deliveries UI", () => {
  it("unhides Webhook in create flow, renders all 6 presets, validates Custom HMAC and 5-operator filters with event_type shortcut", async () => {
    const { store, createSpy } = makeWebhookStore([]);
    const container = await mountPage(store);

    await click(findButton(container, "Create routine"));
    const webhookRadio = findButton(container, "Webhook");
    expect(webhookRadio).toBeDefined();
    await click(webhookRadio);

    const presetButtons = [...container.querySelectorAll<HTMLButtonElement>("[data-webhook-preset]")];
    expect(presetButtons.map((btn) => btn.getAttribute("data-webhook-preset"))).toEqual([
      "simple_url",
      "bearer_token",
      "github",
      "slack",
      "standard_webhooks",
      "custom_hmac",
    ]);

    await clickSel(container, '[data-webhook-preset="custom_hmac"]');
    const titleInput = container.querySelector<HTMLInputElement>('input[name="routineTitle"]');
    const promptInput = container.querySelector<HTMLTextAreaElement>('textarea[name="routinePrompt"]');
    const customHeaderInput = container.querySelector<HTMLInputElement>('input[name="webhookHeader"]');
    expect(customHeaderInput).not.toBeNull();

    await fill(titleInput, "Billing webhook");
    await fill(promptInput, "Inspect billing alert:\n{{body}}");
    await fill(customHeaderInput, "   ");

    await clickSel(container, "[data-webhook-add-filter]");
    await fill(container.querySelector<HTMLInputElement>('input[name="webhookFilterPath-0"]'), "invalid.root");
    await fill(container.querySelector<HTMLInputElement>('input[name="webhookFilterValue-0"]'), "boom");
    await clickSel(container, 'button[type="submit"]');

    expect(createSpy).not.toHaveBeenCalled();
    expect(container.textContent).toContain("Enter a signature header for Custom HMAC.");
    expect(container.textContent).toContain("Enter a signing secret for this signed preset.");
    expect(container.textContent).toContain("Filter 1 needs a path starting with body, headers, or query.");
    expect(titleInput?.value).toBe("Billing webhook");

    await clickSel(container, '[data-webhook-remove-filter="0"]');
    await clickSel(container, '[data-webhook-preset="standard_webhooks"]');

    const secretInput = container.querySelector<HTMLInputElement>("[data-webhook-signing-secret-input]");
    expect(secretInput?.type).toBe("password");
    await fill(secretInput, "not-base64!!!");
    await clickSel(container, 'button[type="submit"]');
    expect(createSpy).not.toHaveBeenCalled();
    expect(container.textContent).toContain("Standard Webhooks secrets must be valid base64");

    await fill(secretInput, "whsec_c2VjcmV0X2tleV8xMjM0NTY=");
    await fill(container.querySelector<HTMLInputElement>('input[name="webhookEventTypeShortcut"]'), "invoice.payment_failed");
    await clickSel(container, "[data-webhook-event-type-add]");

    await clickSel(container, "[data-webhook-add-filter]");
    await clickSel(container, "[data-webhook-add-filter]");
    await fill(container.querySelector<HTMLInputElement>('input[name="webhookFilterPath-1"]'), "body.tier");
    await fill(container.querySelector<HTMLSelectElement>('select[name="webhookFilterOp-1"]'), "in");
    await fill(container.querySelector<HTMLInputElement>('input[name="webhookFilterValue-1"]'), "enterprise, pro");
    await fill(container.querySelector<HTMLInputElement>('input[name="webhookFilterPath-2"]'), "headers.webhook-id");
    await fill(container.querySelector<HTMLSelectElement>('select[name="webhookFilterOp-2"]'), "exists");
    expect(container.querySelector('input[name="webhookFilterValue-2"]')).toBeNull();

    await clickSel(container, 'button[type="submit"]');
    await flush();

    expect(createSpy).toHaveBeenCalledTimes(1);
    expect(createSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        title: "Billing webhook",
        schedule: {
          type: "webhook",
          preset: "standard_webhooks",
          scheme: "StandardWebhooksSvix",
          signatureSet: true,
          signatureHeader: "webhook-signature",
          signaturePrefix: "v1,",
          signatureEncoding: "base64",
          timestampHeader: "webhook-timestamp",
          secret: "whsec_c2VjcmV0X2tleV8xMjM0NTY=",
          filters: [
            { path: "body.event_type", op: "equals", value: "invoice.payment_failed" },
            { path: "body.tier", op: "in", value: ["enterprise", "pro"] },
            { path: "headers.webhook-id", op: "exists" },
          ],
        },
      }),
    );
  });

  it("supports 1-click copy, Token Rotation vs Replace Signing Secret, Capture Mode (0-LLM), Test Event, and Recent Deliveries Drawer with Replay", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });

    const onOpenThread = vi.fn();
    const tokenRoutine = makeWebhookRoutine({
      id: "rt-token-1",
      title: "Token hook",
      schedule: {
        type: "webhook",
        preset: "bearer_token",
        scheme: "BearerOrPathSecret",
        signatureSet: false,
        webhookUrl: "https://hooks.goat.example/v1/hooks/rt-token-1/tok_bearer_99887766",
        bearerToken: "tok_bearer_99887766",
      },
    });
    const { store, rotateSpy, replaceSecretSpy, captureSpy, testEventSpy, deliveriesSpy, replaySpy } = makeWebhookStore([
      makeWebhookRoutine(),
      tokenRoutine,
    ]);
    const container = await mountPage(store, { onOpenThread });

    // Signed HMAC card: masked URL, signing secret copy, replace secret (never Bearer copy or Rotate token).
    const signedCard = container.querySelector<HTMLElement>('[data-routine-row="rt-wh-1"]')!;
    expect(signedCard.querySelector('[data-webhook-url="rt-wh-1"]')?.textContent).toBe("https://hooks.goat.example/v1/••••••••d_01");
    expect(signedCard.querySelector('[data-webhook-secret-preview="rt-wh-1"]')?.textContent).toBe("••••••••abcd");
    expect(signedCard.querySelector('[data-webhook-copy="bearer"]')).toBeNull();
    expect(signedCard.querySelector("[data-webhook-rotate-token]")).toBeNull();

    await clickSel(signedCard, '[data-webhook-copy="url"]');
    expect(writeText).toHaveBeenLastCalledWith("https://hooks.goat.example/v1/wh_prod_01");
    await clickSel(signedCard, '[data-webhook-copy="secret"]');
    expect(writeText).toHaveBeenLastCalledWith("whsec_live_1234567890abcd");

    await clickSel(signedCard, "[data-webhook-replace-secret]");
    const replaceInput = signedCard.querySelector<HTMLInputElement>("[data-webhook-replace-secret-input]");
    expect(replaceInput?.type).toBe("password");
    await fill(replaceInput, "whsec_new_github_key_9999");
    await clickSel(signedCard, "[data-webhook-replace-secret-save]");
    await flush();
    expect(replaceSecretSpy).toHaveBeenCalledWith(
      "rt-wh-1",
      "whsec_new_github_key_9999",
      expect.objectContaining({ type: "webhook", preset: "github" }),
    );
    expect(rotateSpy).not.toHaveBeenCalled();

    // Token/Bearer card: Bearer header copy + Rotate token with inline confirmation.
    const tokenCard = container.querySelector<HTMLElement>('[data-routine-row="rt-token-1"]')!;
    expect(tokenCard.querySelector('[data-webhook-bearer-preview="rt-token-1"]')?.textContent).toBe(
      "Authorization: Bearer ••••••••7766",
    );
    await clickSel(tokenCard, '[data-webhook-copy="bearer"]');
    expect(writeText).toHaveBeenLastCalledWith("Authorization: Bearer tok_bearer_99887766");

    const confirmSpy = vi.spyOn(window, "confirm");
    await clickSel(tokenCard, "[data-webhook-rotate-token]");
    expect(tokenCard.querySelector("[data-webhook-rotate-confirm]")).not.toBeNull();
    await clickSel(tokenCard, "[data-webhook-rotate-confirm-btn]");
    await flush();
    expect(confirmSpy).not.toHaveBeenCalled();
    expect(rotateSpy).toHaveBeenCalledWith("rt-token-1");

    // Capture Mode (0-LLM) + Test Event populates verified sample payload preview.
    const captureSwitch = signedCard.querySelector<HTMLButtonElement>(
      'button[role="switch"][aria-label="Toggle capture mode for Production deploy hook"]',
    );
    expect(captureSwitch?.getAttribute("aria-checked")).toBe("false");
    await click(captureSwitch);
    await flush();
    expect(captureSpy).toHaveBeenCalledWith("rt-wh-1", true, expect.objectContaining({ type: "webhook" }));
    expect(signedCard.textContent).toContain("Waiting for a verified webhook request to capture.");

    await clickSel(signedCard, "[data-webhook-test-event]");
    await flush();
    expect(testEventSpy).toHaveBeenCalledWith("rt-wh-1");
    const sampleBox = signedCard.querySelector('[data-webhook-captured-sample="rt-wh-1"]');
    expect(sampleBox?.textContent).toContain("Verified");
    expect(sampleBox?.textContent).toContain('"service": "api"');

    // Recent Deliveries Drawer: loads, expands payload, replays failed delivery, KO live translation, closes on Escape.
    await clickSel(signedCard, "[data-webhook-deliveries-toggle]");
    await flush();
    expect(deliveriesSpy).toHaveBeenCalledWith("rt-wh-1", 20);
    const drawer = signedCard.querySelector<HTMLElement>("[data-webhook-deliveries-drawer]")!;
    expect(drawer).not.toBeNull();
    expect(drawer.textContent).toContain("Verified GitHub HMAC-SHA256");
    expect(drawer.textContent).toContain("Signature mismatch");

    const failedRow = drawer.querySelector<HTMLElement>('[data-webhook-delivery-id="del-2"]')!;
    expect(failedRow).not.toBeNull();
    await click(findButton(failedRow, "Show payload"));
    expect(failedRow.textContent).toContain('"env":"staging"');

    await click(findButton(failedRow, "Replay"));
    await flush();
    expect(replaySpy).toHaveBeenCalledWith("rt-wh-1", "del-2");
    expect(drawer.textContent).toContain("Replayed");

    await act(async () => {
      document.documentElement.lang = "ko";
      for (let i = 0; i < 6; i += 1) await Promise.resolve();
    });
    expect(container.textContent).toContain("캡처 모드 (0-LLM)");
    expect(container.textContent).toContain("최근 전송 기록");
    expect(container.textContent).toContain("테스트 이벤트 보내기");

    await act(async () => {
      drawer.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(container.querySelector("[data-webhook-deliveries-drawer]")).toBeNull();
  });

  it("never copies HMAC secret as Bearer, clears stale secrets on rotation, deduplicates in-flight mutations across remount, protects against late list overwrites, and closes drawer on Escape from trigger", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });

    let resolveTest: ((value: RoutinesMutationResult<WebhookTestEventResult>) => void) | null = null;
    let resolveDeliveries: ((value: WebhookDeliveriesListResult) => void) | null = null;

    const hmacOnlyRoutine = makeWebhookRoutine({
      id: "rt-hmac",
      schedule: {
        type: "webhook",
        preset: "github",
        scheme: "HmacSha256",
        signatureSet: true,
        signatureHeader: "X-Hub-Signature-256",
        webhookUrl: "https://hooks.goat.example/v1/wh_secret_9999",
        secret: "whsec_hmac_only_1111",
        secretPreview: "••••••••1111",
        bearerToken: null,
      },
    });
    const { store, testEventSpy } = makeWebhookStore([hmacOnlyRoutine], {
      rotateWebhookSecret: vi.fn(
        async (): Promise<RoutinesMutationResult<WebhookSecretRotateResult>> => ({
          ok: true,
          routine: { secret: null, secretPreview: "••••••••2222", bearerToken: null, webhookUrl: null, rotatedAt: "2026-12-18T11:00:00.000Z" },
        }),
      ),
      sendWebhookTestEvent: vi.fn(() => new Promise<Parameters<NonNullable<typeof resolveTest>>[0]>((resolve) => { resolveTest = resolve; })),
      listWebhookDeliveries: vi.fn(() => new Promise<WebhookDeliveriesListResult>((resolve) => { resolveDeliveries = resolve; })),
    });

    const container = await mountPage(store);
    expect(container.querySelector('[data-webhook-copy="bearer"]')).toBeNull();
    expect(container.querySelector("[data-webhook-rotate-token]")).toBeNull();

    await clickSel(container, "[data-webhook-replace-secret]");
    await fill(container.querySelector<HTMLInputElement>("[data-webhook-replace-secret-input]"), "whsec_replaced_hmac_2222");
    await clickSel(container, "[data-webhook-replace-secret-save]");
    await flush();
    expect(container.querySelector<HTMLButtonElement>('[data-webhook-copy="secret"]')).toBeNull();
    expect(container.querySelector('[data-webhook-secret-preview="rt-hmac"]')?.textContent).toBe("••••••••••••");

    // Escape from trigger button closes drawer and restores focus.
    const deliveriesToggle = container.querySelector<HTMLButtonElement>("[data-webhook-deliveries-toggle]");
    await click(deliveriesToggle);
    expect(container.querySelector("[data-webhook-deliveries-drawer]")).not.toBeNull();
    await act(async () => {
      deliveriesToggle?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(container.querySelector("[data-webhook-deliveries-drawer]")).toBeNull();
    expect(document.activeElement).toBe(deliveriesToggle);

    // Controller-level mutex deduplicates in-flight Test Event across unmount/remount.
    await clickSel(container, "[data-webhook-test-event]");
    await clickSel(container, '[data-routine-filter="paused"]');
    expect(container.querySelector('[data-routine-row="rt-hmac"]')).toBeNull();
    await clickSel(container, '[data-routine-filter="active"]');
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-webhook-deliveries-toggle]")?.click();
      container.querySelector<HTMLButtonElement>("[data-webhook-test-event]")?.click();
    });
    expect(store.sendWebhookTestEvent).toHaveBeenCalledTimes(1);
    expect(testEventSpy).not.toHaveBeenCalled();

    // Fresh test delivery resolves before stale deliveries list -> stale list is dropped.
    await act(async () => {
      resolveTest?.({
        ok: true,
        routine: {
          ok: true,
          message: "Test OK",
          delivery: makeDelivery({ deliveryId: "del-fresh-test", receivedAt: "2026-12-18T11:05:00.000Z", reason: "Fresh test delivery" }),
          capturedSample: null,
        },
      });
    });
    await flush();
    await act(async () => {
      resolveDeliveries?.({
        ok: true,
        deliveries: [makeDelivery({ deliveryId: "del-stale", receivedAt: "2026-12-18T09:00:00.000Z", reason: "Stale delivery" })],
      });
    });
    await flush();
    const activeDrawer = container.querySelector<HTMLElement>("[data-webhook-deliveries-drawer]");
    expect(activeDrawer).not.toBeNull();
    expect(activeDrawer?.textContent).toContain("Fresh test delivery");
    expect(activeDrawer?.textContent).not.toContain("Stale delivery");
  });

  it("keeps confirmed Capture OFF when an overlapping bot owner change resolves later with a stale captureMode:true snapshot, and refuses failed replay deliveries", async () => {
    const initialSchedule: RoutineWebhookSchedule = {
      type: "webhook",
      preset: "github",
      scheme: "HmacSha256",
      signatureSet: true,
      signatureHeader: "X-Hub-Signature-256",
      webhookUrl: "https://hooks.goat.dev/v1/wh_overlap_1234",
      secretPreview: "••••••••1234",
      captureMode: true,
    };
    const initialRoutine = makeWebhookRoutine({
      id: "rt-overlap",
      title: "Overlap Guard Hook",
      prompt: "Triage {{body}}",
      schedule: initialSchedule,
      lastRunAt: null,
      lastRunStatus: "never",
      lastRunThreadId: null,
      projectTitle: "Core",
      createdAt: "2026-12-18T10:00:00.000Z",
      boundThreadId: "bot-a",
    });
    let resolveCaptureOff: ((result: RoutinesMutationResult<RoutineEntry>) => void) | null = null;
    let resolveOwnerUpdate: ((result: RoutinesMutationResult<RoutineEntry>) => void) | null = null;

    const { store } = makeWebhookStore([initialRoutine], {
      updateRoutine: vi.fn(() => new Promise<RoutinesMutationResult<RoutineEntry>>((resolve) => { resolveOwnerUpdate = resolve; })),
      setWebhookCaptureMode: vi.fn(() => new Promise<RoutinesMutationResult<RoutineEntry>>((resolve) => { resolveCaptureOff = resolve; })),
      listWebhookDeliveries: vi.fn(async () => ({
        ok: true as const,
        deliveries: [
          makeDelivery({ deliveryId: "d2", status: "failed", ok: false, reason: "Signature rejected", payloadPreview: '{"ok":false}' }),
        ],
      })),
      // Custom store returning ok:true with a failed delivery record must still fail closed.
      replayWebhookDelivery: vi.fn(async () => ({
        ok: true as const,
        routine: makeDelivery({
          deliveryId: "d2-replay",
          receivedAt: "2026-12-18T10:01:00.000Z",
          status: "failed",
          ok: false,
          reason: "Signature mismatch on replay",
          payloadPreview: '{"ok":false}',
          replayedFromDeliveryId: "d2",
        }),
      })),
    });

    const container = await mountPage(store, {
      bots: [
        { botId: "b-a", name: "Alpha Bot", threadId: "bot-a" },
        { botId: "b-b", name: "Beta Bot", threadId: "bot-b" },
      ],
    });

    const captureSwitchSel = '[data-webhook-capture-section="rt-overlap"] button[role="switch"]';
    expect(container.querySelector<HTMLButtonElement>(captureSwitchSel)?.getAttribute("aria-checked")).toBe("true");
    await clickSel(container, captureSwitchSel);

    const ownerSelect = container.querySelector<HTMLSelectElement>("[data-routine-bot-select]");
    expect(ownerSelect?.value).toBe("bot-a");
    await fill(ownerSelect, "bot-b");

    await act(async () => {
      resolveCaptureOff?.({ ok: true, routine: { ...initialRoutine, schedule: { ...initialSchedule, captureMode: false } } });
    });
    await flush();
    expect(container.querySelector<HTMLButtonElement>(captureSwitchSel)?.getAttribute("aria-checked")).toBe("false");

    await act(async () => {
      resolveOwnerUpdate?.({
        ok: true,
        routine: { ...initialRoutine, boundThreadId: "bot-b", schedule: { ...initialSchedule, captureMode: true } },
      });
    });
    await flush();
    expect(container.querySelector<HTMLButtonElement>(captureSwitchSel)?.getAttribute("aria-checked")).toBe("false");
    expect(container.querySelector<HTMLSelectElement>("[data-routine-bot-select]")?.value).toBe("bot-b");

    await clickSel(container, "[data-webhook-deliveries-toggle]");
    await flush();
    const d2Row = container.querySelector<HTMLElement>('[data-webhook-delivery-id="d2"]')!;
    await click(findButton(d2Row, "Replay"));
    await flush();
    const drawerText = container.querySelector("[data-webhook-deliveries-drawer]")?.textContent ?? "";
    expect(drawerText).toContain("Signature mismatch on replay");
    expect(drawerText).not.toContain("Delivery queued for replay.");
  });
});
