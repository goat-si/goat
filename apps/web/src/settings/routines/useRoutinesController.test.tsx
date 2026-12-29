// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  RoutineEntry,
  RoutineWebhookSchedule,
  RoutinesListResult,
  RoutinesMutationResult,
  RoutinesStorePort,
} from "./types.ts";
import { ROUTINE_RUNNING_REFRESH_MS, useRoutinesController, type RoutinesController } from "./useRoutinesController.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

type RotatePayload = {
  readonly secret: string;
  readonly secretPreview: string;
  readonly bearerToken: string;
  readonly webhookUrl: string | null;
  readonly rotatedAt: string;
};

function routine(overrides: Partial<RoutineEntry> = {}): RoutineEntry {
  return {
    id: "r1",
    title: "Restart catch-up probe",
    prompt: "Say exactly: restart catchup probe ok",
    enabled: true,
    schedule: { type: "fixed_time", timeOfDay: "10:54" },
    nextRunAt: null,
    lastRunAt: "2026-12-12T18:54:00.000Z",
    lastRunStatus: "running",
    lastRunError: null,
    lastRunThreadId: null,
    notificationPolicy: "all_runs",
    projectTitle: null,
    createdBy: "user",
    createdByThreadId: null,
    createdByThreadTitle: null,
    createdAt: "2026-12-12T18:00:00.000Z",
    boundThreadId: null,
    ...overrides,
  };
}

function webhookRoutine(
  id: string,
  schedule: Partial<RoutineWebhookSchedule> = {},
  overrides: Partial<RoutineEntry> = {},
): RoutineEntry {
  return routine({
    id,
    lastRunStatus: "never",
    ...overrides,
    schedule: { type: "webhook", signatureSet: true, ...schedule },
  });
}

function rotateOk(
  secret: string,
  secretPreview: string,
  bearerToken: string,
  webhookUrl: string | null,
  rotatedAt = "2026-12-18T11:00:00.000Z",
): RoutinesMutationResult<RotatePayload> {
  return { ok: true, routine: { secret, secretPreview, bearerToken, webhookUrl, rotatedAt } };
}

interface Deferred<T> {
  readonly promise: Promise<T>;
  readonly resolve: (value: T) => void;
}

function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((r) => (resolve = r));
  return { promise, resolve };
}

function scriptedStore() {
  const lists: Deferred<RoutinesListResult>[] = [];
  const unused = (): Promise<never> => Promise.reject(new Error("not used"));
  const store: RoutinesStorePort & { runs: Deferred<RoutinesMutationResult<RoutineEntry>>[] } = {
    runs: [],
    listRoutines: () => {
      const next = deferred<RoutinesListResult>();
      lists.push(next);
      return next.promise;
    },
    createRoutine: unused,
    updateRoutine: unused,
    setRoutineEnabled: unused,
    runRoutineNow: () => {
      const next = deferred<RoutinesMutationResult<RoutineEntry>>();
      store.runs.push(next);
      return next.promise;
    },
    deleteRoutine: () => Promise.resolve({ ok: true }),
  };
  return { store, lists };
}

let root: Root | null = null;
let container: HTMLDivElement;
let latest: RoutinesController | null = null;

function Probe({ store }: { readonly store: RoutinesStorePort }) {
  latest = useRoutinesController({ store });
  return null;
}

async function settle(): Promise<void> {
  await act(async () => {
    for (let i = 0; i < 5; i += 1) await Promise.resolve();
  });
}

async function mount(store: RoutinesStorePort): Promise<void> {
  root = createRoot(container);
  await act(async () => {
    root?.render(<Probe store={store} />);
  });
}

async function rerender(store: RoutinesStorePort): Promise<void> {
  await act(async () => {
    root?.render(<Probe store={store} />);
  });
}

async function tick(): Promise<void> {
  await act(async () => {
    vi.advanceTimersByTime(ROUTINE_RUNNING_REFRESH_MS);
  });
  await settle();
}

const ok = (routines: readonly RoutineEntry[]): RoutinesListResult => ({ ok: true, routines });

async function resolveList(lists: Deferred<RoutinesListResult>[], index: number, entries: readonly RoutineEntry[]): Promise<void> {
  lists[index]?.resolve(ok(entries));
  await settle();
}

function webhookSchedule(): RoutineWebhookSchedule {
  const schedule = latest?.routines[0]?.schedule;
  expect(schedule?.type).toBe("webhook");
  return schedule as RoutineWebhookSchedule;
}

beforeEach(() => {
  vi.useFakeTimers();
  container = document.createElement("div");
  document.body.append(container);
});

afterEach(async () => {
  if (root) {
    const r = root;
    await act(async () => r.unmount());
  }
  root = null;
  latest = null;
  container.remove();
  vi.useRealTimers();
});

describe("useRoutinesController running refresh (#5704)", () => {
  it("moves a routine from Running to its result without a reload, then stops refreshing", async () => {
    const { store, lists } = scriptedStore();
    await mount(store);
    await resolveList(lists, 0, [routine()]);
    expect(latest?.routines[0]?.lastRunStatus).toBe("running");

    await tick();
    expect(lists).toHaveLength(2);
    // One refresh at a time: a slow answer is not stacked on.
    await tick();
    expect(lists).toHaveLength(2);
    await resolveList(lists, 1, [routine({ lastRunStatus: "succeeded", runCount: 2 })]);
    expect(latest?.routines[0]?.lastRunStatus).toBe("succeeded");
    expect(latest?.loadState.kind).toBe("ready");

    await tick();
    await tick();
    expect(lists).toHaveLength(2);
  });

  it("drops a refresh that answers after a newer Run now, and refreshes that run until it settles", async () => {
    const { store, lists } = scriptedStore();
    await mount(store);
    await resolveList(lists, 0, [routine({ lastRunStatus: "succeeded" })]);
    await tick();
    expect(lists).toHaveLength(1);

    let run: Promise<unknown> = Promise.resolve();
    await act(async () => { run = latest?.handleRunNow("r1") ?? Promise.resolve(); });
    store.runs[0]?.resolve({ ok: true, routine: routine({ lastRunStatus: "running" }) });
    await act(async () => { await run; });
    expect(latest?.routines[0]?.lastRunStatus).toBe("running");

    await tick();
    expect(lists).toHaveLength(2);
    await act(async () => { run = latest?.handleRunNow("r1") ?? Promise.resolve(); });
    await resolveList(lists, 1, [routine({ lastRunStatus: "failed", lastRunError: "old run" })]);
    store.runs[1]?.resolve({ ok: true, routine: routine({ lastRunStatus: "running", runCount: 3 }) });
    await act(async () => { await run; });
    expect(latest?.routines[0]).toMatchObject({ lastRunStatus: "running", runCount: 3 });

    await tick();
    expect(lists).toHaveLength(3);
    await resolveList(lists, 2, [routine({ lastRunStatus: "succeeded", runCount: 3 })]);
    expect(latest?.routines[0]?.lastRunStatus).toBe("succeeded");
  });

  it("never resurrects a routine deleted while a refresh was out, and stops when the page closes", async () => {
    const { store, lists } = scriptedStore();
    await mount(store);
    await resolveList(lists, 0, [routine()]);
    await tick();
    expect(lists).toHaveLength(2);

    await act(async () => { await latest?.handleDelete("r1"); });
    expect(latest?.routines).toHaveLength(0);
    await resolveList(lists, 1, [routine()]);
    expect(latest?.routines).toHaveLength(0);

    const second = scriptedStore();
    await act(async () => root?.unmount());
    root = null;
    await mount(second.store);
    await resolveList(second.lists, 0, [routine()]);
    await tick();
    expect(second.lists).toHaveLength(2);
    await act(async () => root?.unmount());
    root = null;
    await resolveList(second.lists, 1, [routine({ lastRunStatus: "succeeded" })]);
    await tick();
    expect(second.lists).toHaveLength(2);
  });

  it("refreshes idle webhook routines while Capture Mode (0-LLM) is enabled so external captured samples arrive", async () => {
    const { store, lists } = scriptedStore();
    await mount(store);
    await resolveList(lists, 0, [webhookRoutine("wh-cap", { captureMode: true, capturedSample: null })]);
    expect(lists).toHaveLength(1);

    await tick();
    expect(lists).toHaveLength(2);
    await resolveList(lists, 1, [
      webhookRoutine("wh-cap", {
        captureMode: false,
        capturedSample: {
          receivedAt: "2026-12-18T10:30:00.000Z",
          verified: true,
          reason: null,
          eventType: "deploy.failed",
          headers: null,
          payload: '{"event_type":"deploy.failed"}',
        },
      }),
    ]);
    expect(webhookSchedule().capturedSample?.eventType).toBe("deploy.failed");

    await tick();
    expect(lists).toHaveLength(2);
  });

  it("preserves rotated one-time credentials across same-rotation Capture Mode polling and clears them when replaced", async () => {
    const { store, lists } = scriptedStore();
    store.rotateWebhookSecret = vi.fn(async () =>
      rotateOk("whsec_rotated_once_4455", "••••••••4455", "tok_rotated_once_4455", "https://hooks.goat.dev/v1/wh_new_1", "2026-12-18T10:35:00.000Z"),
    );
    await mount(store);
    await resolveList(lists, 0, [
      webhookRoutine("wh-rot", { webhookUrl: "https://hooks.goat.dev/v1/wh_old_0", secretPreview: "••••••••0000", captureMode: true }),
    ]);

    await act(async () => { await latest?.handleRotateWebhookSecret("wh-rot"); });
    expect(webhookSchedule()).toMatchObject({ secret: "whsec_rotated_once_4455", bearerToken: "tok_rotated_once_4455" });

    // Same-rotation masked poll keeps copyable credentials hydrated.
    await tick();
    expect(lists).toHaveLength(2);
    await resolveList(lists, 1, [
      webhookRoutine("wh-rot", { webhookUrl: "https://hooks.goat.dev/v1/wh_new_1", secretPreview: "••••••••4455", captureMode: true }),
    ]);
    expect(webhookSchedule()).toMatchObject({ secret: "whsec_rotated_once_4455", bearerToken: "tok_rotated_once_4455" });

    // Newer rotation preview clears transient credentials immediately.
    await tick();
    expect(lists).toHaveLength(3);
    await resolveList(lists, 2, [
      webhookRoutine("wh-rot", { webhookUrl: "https://hooks.goat.dev/v1/wh_new_1", secretPreview: "••••••••9999", captureMode: false }),
    ]);
    const afterReplaced = webhookSchedule();
    expect(afterReplaced.secret).toBeUndefined();
    expect(afterReplaced.bearerToken).toBeUndefined();
  });

  it("scopes in-flight rotation to the active store, clears prior key during a second rotation, and never resurfaces replaced bearer tokens", async () => {
    const storeA = scriptedStore();
    const storeB = scriptedStore();
    const pendingRotateA = deferred<RoutinesMutationResult<RotatePayload>>();
    storeA.store.rotateWebhookSecret = vi.fn(() => pendingRotateA.promise);

    await mount(storeA.store);
    await resolveList(storeA.lists, 0, [
      webhookRoutine("wh-shared", {
        webhookUrl: "https://hooks.goat.dev/v1/store_a",
        secretPreview: "••••••••1111",
        secret: "whsec_store_a_old",
        bearerToken: "tok_store_a_old",
      }),
    ]);

    let rotatePromiseA: Promise<unknown> | undefined;
    await act(async () => { rotatePromiseA = latest?.handleRotateWebhookSecret("wh-shared"); });
    expect(rotatePromiseA).toBeDefined();
    expect(webhookSchedule().secret).toBeNull();
    expect(webhookSchedule().bearerToken).toBeNull();

    // Swap store to B while A's rotation is in flight.
    await rerender(storeB.store);
    await resolveList(storeB.lists, 0, [
      webhookRoutine("wh-shared", { webhookUrl: "https://hooks.goat.dev/v1/store_b", secretPreview: "••••••••2222" }),
    ]);

    await act(async () => {
      pendingRotateA.resolve(rotateOk("whsec_store_a_leaked", "••••••••9999", "tok_store_a_leaked", "https://hooks.goat.dev/v1/store_a_rotated"));
      await rotatePromiseA;
    });
    const storeBSched = webhookSchedule();
    expect(storeBSched).toMatchObject({ webhookUrl: "https://hooks.goat.dev/v1/store_b", secretPreview: "••••••••2222" });
    expect(storeBSched.secret).toBeUndefined();
    expect(storeBSched.bearerToken).toBeUndefined();

    // New bearer on poll invalidates cached bearer so a later masked poll cannot resurrect the old bearer.
    const storeC = scriptedStore();
    storeC.store.rotateWebhookSecret = vi.fn(async () =>
      rotateOk("whsec_c_1", "••••••••1010", "tok_c_old", "https://hooks.goat.dev/v1/store_c", "2026-12-18T11:01:00.000Z"),
    );
    await rerender(storeC.store);
    await resolveList(storeC.lists, 0, [
      webhookRoutine("wh-c", { webhookUrl: "https://hooks.goat.dev/v1/store_c", secretPreview: "••••••••0000", captureMode: true }),
    ]);
    await act(async () => { await latest?.handleRotateWebhookSecret("wh-c"); });

    await tick();
    await resolveList(storeC.lists, 1, [
      webhookRoutine("wh-c", { webhookUrl: "https://hooks.goat.dev/v1/store_c", secretPreview: "••••••••1010", bearerToken: "tok_c_new", captureMode: true }),
    ]);
    await tick();
    await resolveList(storeC.lists, 2, [
      webhookRoutine("wh-c", { webhookUrl: "https://hooks.goat.dev/v1/store_c", secretPreview: "••••••••1010", captureMode: false }),
    ]);
    const afterOmit = webhookSchedule();
    expect(afterOmit.bearerToken).toBeUndefined();
    expect(afterOmit.secret).toBeUndefined();
  });

  it("seeds one-time create credentials and preserves transient credentials across masked captureMode toggle", async () => {
    const { store, lists } = scriptedStore();
    const baseSched = { webhookUrl: "https://hooks.goat.dev/v1/wh_created", secretPreview: "••••••••7777" };
    store.createRoutine = vi.fn(async () => ({
      ok: true as const,
      routine: webhookRoutine(
        "wh-created",
        { ...baseSched, secret: "whsec_created_once_7777", bearerToken: "tok_created_once_7777", captureMode: true },
        { title: "New hook" },
      ),
    }));
    store.setWebhookCaptureMode = vi.fn(async (_id, captureMode) => ({
      ok: true as const,
      routine: webhookRoutine("wh-created", { ...baseSched, captureMode }, { title: "New hook" }),
    }));
    await mount(store);
    await resolveList(lists, 0, []);

    await act(async () => {
      await latest?.handleCreateRoutine({
        title: "New hook",
        prompt: "Handle {{body}}",
        enabled: true,
        schedule: { type: "webhook", signatureSet: true, captureMode: true },
        notificationPolicy: "all_runs",
        boundThreadId: null,
      });
    });
    expect(webhookSchedule()).toMatchObject({ secret: "whsec_created_once_7777", bearerToken: "tok_created_once_7777" });

    await tick();
    expect(lists).toHaveLength(2);
    await resolveList(lists, 1, [webhookRoutine("wh-created", { ...baseSched, captureMode: true }, { title: "New hook" })]);
    expect(webhookSchedule()).toMatchObject({ secret: "whsec_created_once_7777", bearerToken: "tok_created_once_7777" });

    await act(async () => { await latest?.handleToggleCaptureMode("wh-created", false); });
    expect(webhookSchedule()).toMatchObject({
      captureMode: false,
      secret: "whsec_created_once_7777",
      bearerToken: "tok_created_once_7777",
    });
  });

  it("prevents a delayed pre-rotation Capture OFF reply from clobbering a completed Rotate and blocks mid-rotation polls from resurfacing old URL/bearer", async () => {
    const { store, lists } = scriptedStore();
    const pendingCaptureOff = deferred<RoutinesMutationResult<RoutineEntry>>();
    const pendingSecondRotate = deferred<RoutinesMutationResult<RotatePayload>>();
    let rotateCall = 0;
    store.setWebhookCaptureMode = vi.fn(() => pendingCaptureOff.promise);
    store.rotateWebhookSecret = vi.fn(() =>
      ++rotateCall === 1
        ? Promise.resolve(rotateOk("whsec_new_rot1", "••••••••rot1", "tok_new_rot1", "https://hooks.goat.dev/v1/wh_new_rot1", "2026-12-18T11:20:00.000Z"))
        : pendingSecondRotate.promise,
    );

    const oldSched = { webhookUrl: "https://hooks.goat.dev/v1/wh_old_0", secretPreview: "••••••••old0" };
    const rot1Sched = { webhookUrl: "https://hooks.goat.dev/v1/wh_new_rot1", secretPreview: "••••••••rot1" };
    await mount(store);
    await resolveList(lists, 0, [webhookRoutine("wh-race", { ...oldSched, captureMode: true }, { title: "Race hook" })]);

    let capturePromise: Promise<unknown> | undefined;
    await act(async () => { capturePromise = latest?.handleToggleCaptureMode("wh-race", false); });
    await act(async () => { await latest?.handleRotateWebhookSecret("wh-race"); });

    await act(async () => {
      pendingCaptureOff.resolve({ ok: true, routine: webhookRoutine("wh-race", { ...oldSched, captureMode: false }, { title: "Race hook" }) });
      await capturePromise;
    });
    expect(webhookSchedule()).toMatchObject({
      captureMode: false,
      webhookUrl: "https://hooks.goat.dev/v1/wh_new_rot1",
      secret: "whsec_new_rot1",
      bearerToken: "tok_new_rot1",
      secretPreview: "••••••••rot1",
    });

    store.runRoutineNow = vi.fn(async () => ({
      ok: true as const,
      routine: webhookRoutine("wh-race", { ...rot1Sched, captureMode: false }, { title: "Race hook", lastRunStatus: "running" }),
    }));
    await act(async () => { await latest?.handleRunNow("wh-race"); });

    let secondRotatePromise: Promise<unknown> | undefined;
    await act(async () => { secondRotatePromise = latest?.handleRotateWebhookSecret("wh-race"); });
    expect(webhookSchedule()).toMatchObject({ webhookUrl: null, secret: null, bearerToken: null });

    await tick();
    expect(lists).toHaveLength(2);
    await resolveList(lists, 1, [
      webhookRoutine("wh-race", { ...rot1Sched, bearerToken: "tok_new_rot1", captureMode: false }, { title: "Race hook", lastRunStatus: "running" }),
    ]);
    expect(webhookSchedule()).toMatchObject({ webhookUrl: null, secret: null, bearerToken: null });

    await act(async () => {
      pendingSecondRotate.resolve(rotateOk("whsec_new_rot2", "••••••••rot2", "tok_new_rot2", null, "2026-12-18T11:25:00.000Z"));
      await secondRotatePromise;
    });
    expect(webhookSchedule()).toMatchObject({
      webhookUrl: "https://hooks.goat.dev/v1/wh_new_rot1",
      secret: "whsec_new_rot2",
      bearerToken: "tok_new_rot2",
    });
  });

  it("preserves new credentials when Capture OFF starts during Rotate and resolves after Rotate, and keeps store B rotating marker isolated from store A", async () => {
    const storeA = scriptedStore();
    const pendingRotateA = deferred<RoutinesMutationResult<RotatePayload>>();
    const pendingCaptureOffA = deferred<RoutinesMutationResult<RoutineEntry>>();
    storeA.store.rotateWebhookSecret = vi.fn(() => pendingRotateA.promise);
    storeA.store.setWebhookCaptureMode = vi.fn(() => pendingCaptureOffA.promise);

    await mount(storeA.store);
    const revOld = { webhookUrl: "https://hooks.goat.dev/v1/rev_old", secretPreview: "••••••••old0" };
    await resolveList(storeA.lists, 0, [webhookRoutine("wh-rev", { ...revOld, captureMode: true }, { title: "Reverse order hook" })]);

    let rotatePromiseA: Promise<unknown> | undefined;
    let capturePromiseA: Promise<unknown> | undefined;
    await act(async () => { rotatePromiseA = latest?.handleRotateWebhookSecret("wh-rev"); });
    await act(async () => { capturePromiseA = latest?.handleToggleCaptureMode("wh-rev", false); });
    await act(async () => {
      pendingRotateA.resolve(rotateOk("whsec_rev_new", "••••••••new9", "tok_rev_new", "https://hooks.goat.dev/v1/rev_new", "2026-12-18T11:30:00.000Z"));
      await rotatePromiseA;
    });
    await act(async () => {
      pendingCaptureOffA.resolve({ ok: true, routine: webhookRoutine("wh-rev", { ...revOld, captureMode: false }, { title: "Reverse order hook" }) });
      await capturePromiseA;
    });
    expect(webhookSchedule()).toMatchObject({
      captureMode: false,
      webhookUrl: "https://hooks.goat.dev/v1/rev_new",
      secret: "whsec_rev_new",
      bearerToken: "tok_rev_new",
      secretPreview: "••••••••new9",
    });

    // Cross-store pending rotation marker isolation.
    const store1 = scriptedStore();
    const store2 = scriptedStore();
    const rot1 = deferred<RoutinesMutationResult<RotatePayload>>();
    const rot2 = deferred<RoutinesMutationResult<RotatePayload>>();
    store1.store.rotateWebhookSecret = vi.fn(() => rot1.promise);
    store2.store.rotateWebhookSecret = vi.fn(() => rot2.promise);

    await rerender(store1.store);
    await resolveList(store1.lists, 0, [
      webhookRoutine("wh-iso", { webhookUrl: "https://hooks.goat.dev/v1/iso_a", secretPreview: "••••••••aaaa" }, { lastRunStatus: "running" }),
    ]);
    let rot1Promise: Promise<unknown> | undefined;
    await act(async () => { rot1Promise = latest?.handleRotateWebhookSecret("wh-iso"); });

    await rerender(store2.store);
    const isoB = webhookRoutine(
      "wh-iso",
      { webhookUrl: "https://hooks.goat.dev/v1/iso_b", secretPreview: "••••••••bbbb", bearerToken: "tok_iso_b_old" },
      { lastRunStatus: "running" },
    );
    await resolveList(store2.lists, 0, [isoB]);

    await act(async () => { void latest?.handleRotateWebhookSecret("wh-iso"); });
    await act(async () => {
      rot1.resolve(rotateOk("whsec_iso_a_new", "••••••••1111", "tok_iso_a_new", "https://hooks.goat.dev/v1/iso_a_new", "2026-12-18T11:31:00.000Z"));
      await rot1Promise;
    });

    await tick();
    expect(store2.lists).toHaveLength(2);
    await resolveList(store2.lists, 1, [isoB]);
    expect(webhookSchedule()).toMatchObject({ webhookUrl: null, bearerToken: null, secret: null });
  });
});
