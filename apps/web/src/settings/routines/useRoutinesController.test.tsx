// @vitest-environment jsdom
// #5704: an open Routines page lists routines again while one shows Running, so Last run settles and Run now turns
// back on without leaving the page. Refreshes run one at a time, stop once nothing runs, and never overwrite a newer
// mutation or reach an unmounted page.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { RoutineEntry, RoutinesListResult, RoutinesMutationResult, RoutinesStorePort } from "./types.ts";
import { ROUTINE_RUNNING_REFRESH_MS, useRoutinesController, type RoutinesController } from "./useRoutinesController.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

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

interface Deferred<T> {
  readonly promise: Promise<T>;
  readonly resolve: (value: T) => void;
}

function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((r) => (resolve = r));
  return { promise, resolve };
}

/** A store whose every list call waits for the test to answer it. */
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

async function tick(): Promise<void> {
  await act(async () => {
    vi.advanceTimersByTime(ROUTINE_RUNNING_REFRESH_MS);
  });
  await settle();
}

const ok = (routines: readonly RoutineEntry[]): RoutinesListResult => ({ ok: true, routines });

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
    lists[0]?.resolve(ok([routine()]));
    await settle();
    expect(latest?.routines[0]?.lastRunStatus).toBe("running");

    await tick();
    expect(lists).toHaveLength(2);
    // One refresh at a time: a slow answer is not stacked on.
    await tick();
    expect(lists).toHaveLength(2);
    lists[1]?.resolve(ok([routine({ lastRunStatus: "succeeded", runCount: 2 })]));
    await settle();
    expect(latest?.routines[0]?.lastRunStatus).toBe("succeeded");
    expect(latest?.loadState.kind).toBe("ready");

    await tick();
    await tick();
    expect(lists).toHaveLength(2);
  });

  it("drops a refresh that answers after a newer Run now, and refreshes that run until it settles", async () => {
    const { store, lists } = scriptedStore();
    await mount(store);
    lists[0]?.resolve(ok([routine({ lastRunStatus: "succeeded" })]));
    await settle();
    await tick();
    expect(lists).toHaveLength(1);

    let run: Promise<unknown> = Promise.resolve();
    await act(async () => {
      run = latest?.handleRunNow("r1") ?? Promise.resolve();
    });
    store.runs[0]?.resolve({ ok: true, routine: routine({ lastRunStatus: "running" }) });
    await act(async () => {
      await run;
    });
    expect(latest?.routines[0]?.lastRunStatus).toBe("running");

    await tick();
    expect(lists).toHaveLength(2);
    // A second Run now starts while that refresh is out; the refresh then answers with older data.
    await act(async () => {
      run = latest?.handleRunNow("r1") ?? Promise.resolve();
    });
    lists[1]?.resolve(ok([routine({ lastRunStatus: "failed", lastRunError: "old run" })]));
    await settle();
    store.runs[1]?.resolve({ ok: true, routine: routine({ lastRunStatus: "running", runCount: 3 }) });
    await act(async () => {
      await run;
    });
    expect(latest?.routines[0]?.lastRunStatus).toBe("running");
    expect(latest?.routines[0]?.runCount).toBe(3);

    await tick();
    expect(lists).toHaveLength(3);
    lists[2]?.resolve(ok([routine({ lastRunStatus: "succeeded", runCount: 3 })]));
    await settle();
    expect(latest?.routines[0]?.lastRunStatus).toBe("succeeded");
  });

  it("never resurrects a routine deleted while a refresh was out, and stops when the page closes", async () => {
    const { store, lists } = scriptedStore();
    await mount(store);
    lists[0]?.resolve(ok([routine()]));
    await settle();
    await tick();
    expect(lists).toHaveLength(2);
    await act(async () => {
      await latest?.handleDelete("r1");
    });
    expect(latest?.routines).toHaveLength(0);
    lists[1]?.resolve(ok([routine()]));
    await settle();
    expect(latest?.routines).toHaveLength(0);

    const second = scriptedStore();
    await act(async () => root?.unmount());
    root = null;
    await mount(second.store);
    second.lists[0]?.resolve(ok([routine()]));
    await settle();
    await tick();
    expect(second.lists).toHaveLength(2);
    await act(async () => root?.unmount());
    root = null;
    second.lists[1]?.resolve(ok([routine({ lastRunStatus: "succeeded" })]));
    await settle();
    await tick();
    expect(second.lists).toHaveLength(2);
  });

  it("refreshes idle webhook routines while Capture Mode (0-LLM) is enabled so external captured samples arrive", async () => {
    const { store, lists } = scriptedStore();
    await mount(store);
    const waitingHook = routine({
      id: "wh-cap",
      lastRunStatus: "never",
      schedule: {
        type: "webhook",
        signatureSet: true,
        captureMode: true,
        capturedSample: null,
      },
    });
    lists[0]?.resolve(ok([waitingHook]));
    await settle();
    expect(lists).toHaveLength(1);

    await tick();
    expect(lists).toHaveLength(2);
    lists[1]?.resolve(
      ok([
        routine({
          ...waitingHook,
          schedule: {
            type: "webhook",
            signatureSet: true,
            captureMode: false,
            capturedSample: {
              receivedAt: "2026-12-18T10:30:00.000Z",
              verified: true,
              reason: null,
              eventType: "deploy.failed",
              headers: null,
              payload: '{"event_type":"deploy.failed"}',
            },
          },
        }),
      ]),
    );
    await settle();
    const updated = latest?.routines[0];
    expect(updated?.schedule.type === "webhook" && updated.schedule.capturedSample?.eventType).toBe("deploy.failed");

    // Once captureMode turns off and nothing is running, polling stops.
    await tick();
    expect(lists).toHaveLength(2);
  });

  it("preserves rotated one-time credentials across same-rotation Capture Mode polling and clears them when replaced", async () => {
    const { store, lists } = scriptedStore();
    store.rotateWebhookSecret = vi.fn(async () => ({
      ok: true as const,
      routine: {
        secret: "whsec_rotated_once_4455",
        secretPreview: "••••••••4455",
        bearerToken: "tok_rotated_once_4455",
        webhookUrl: "https://hooks.goat.dev/v1/wh_new_1",
        rotatedAt: "2026-12-18T10:35:00.000Z",
      },
    }));
    await mount(store);
    const captureHook = routine({
      id: "wh-rot",
      lastRunStatus: "never",
      schedule: {
        type: "webhook",
        signatureSet: true,
        webhookUrl: "https://hooks.goat.dev/v1/wh_old_0",
        secretPreview: "••••••••0000",
        captureMode: true,
      },
    });
    lists[0]?.resolve(ok([captureHook]));
    await settle();

    await act(async () => {
      await latest?.handleRotateWebhookSecret("wh-rot");
    });
    const afterRotate = latest?.routines[0]?.schedule;
    expect(afterRotate?.type === "webhook" && afterRotate.secret).toBe("whsec_rotated_once_4455");
    expect(afterRotate?.type === "webhook" && afterRotate.bearerToken).toBe("tok_rotated_once_4455");

    // Polling returns masked metadata only for the same rotation -> copyable credentials stay hydrated.
    await tick();
    expect(lists).toHaveLength(2);
    lists[1]?.resolve(
      ok([
        routine({
          ...captureHook,
          schedule: {
            type: "webhook",
            signatureSet: true,
            webhookUrl: "https://hooks.goat.dev/v1/wh_new_1",
            secretPreview: "••••••••4455",
            captureMode: true,
          },
        }),
      ]),
    );
    await settle();
    const afterSamePoll = latest?.routines[0]?.schedule;
    expect(afterSamePoll?.type === "webhook" && afterSamePoll.secret).toBe("whsec_rotated_once_4455");
    expect(afterSamePoll?.type === "webhook" && afterSamePoll.bearerToken).toBe("tok_rotated_once_4455");

    // Server reports a newer rotation preview from another device -> transient credentials are immediately cleared.
    await tick();
    expect(lists).toHaveLength(3);
    lists[2]?.resolve(
      ok([
        routine({
          ...captureHook,
          schedule: {
            type: "webhook",
            signatureSet: true,
            webhookUrl: "https://hooks.goat.dev/v1/wh_new_1",
            secretPreview: "••••••••9999",
            captureMode: false,
          },
        }),
      ]),
    );
    await settle();
    const afterReplacedPoll = latest?.routines[0]?.schedule;
    expect(afterReplacedPoll?.type === "webhook" && afterReplacedPoll.secret).toBeUndefined();
    expect(afterReplacedPoll?.type === "webhook" && afterReplacedPoll.bearerToken).toBeUndefined();
  });

  it("scopes in-flight rotation to the active store, clears prior key during a second rotation, and never resurfaces replaced bearer tokens", async () => {
    const storeA = scriptedStore();
    const storeB = scriptedStore();
    const pendingRotateA = deferred<RoutinesMutationResult<{ secret: string; secretPreview: string; bearerToken: string; webhookUrl: string; rotatedAt: string }>>();
    storeA.store.rotateWebhookSecret = vi.fn(() => pendingRotateA.promise);

    await mount(storeA.store);
    storeA.lists[0]?.resolve(
      ok([
        routine({
          id: "wh-shared",
          lastRunStatus: "never",
          schedule: {
            type: "webhook",
            signatureSet: true,
            webhookUrl: "https://hooks.goat.dev/v1/store_a",
            secretPreview: "••••••••1111",
            secret: "whsec_store_a_old",
            bearerToken: "tok_store_a_old",
          },
        }),
      ]),
    );
    await settle();

    // Start a deferred rotation in store A: prior copyable secret/bearer must clear immediately while pending.
    let rotatePromiseA: Promise<unknown> | undefined;
    await act(async () => {
      rotatePromiseA = latest?.handleRotateWebhookSecret("wh-shared");
    });
    expect(rotatePromiseA).toBeDefined();
    const whilePending = latest?.routines[0]?.schedule;
    expect(whilePending?.type === "webhook" && whilePending.secret).toBeNull();
    expect(whilePending?.type === "webhook" && whilePending.bearerToken).toBeNull();

    // Swap store prop to store B (same task id, different URL/preview) while controller remains mounted.
    await act(async () => {
      root?.render(<Probe store={storeB.store} />);
    });
    storeB.lists[0]?.resolve(
      ok([
        routine({
          id: "wh-shared",
          lastRunStatus: "never",
          schedule: {
            type: "webhook",
            signatureSet: true,
            webhookUrl: "https://hooks.goat.dev/v1/store_b",
            secretPreview: "••••••••2222",
          },
        }),
      ]),
    );
    await settle();

    // Resolve store A's stale rotation -> store B must stay completely untouched.
    await act(async () => {
      pendingRotateA.resolve({
        ok: true,
        routine: {
          secret: "whsec_store_a_leaked",
          secretPreview: "••••••••9999",
          bearerToken: "tok_store_a_leaked",
          webhookUrl: "https://hooks.goat.dev/v1/store_a_rotated",
          rotatedAt: "2026-12-18T11:00:00.000Z",
        },
      });
      await rotatePromiseA;
    });
    const storeBSchedule = latest?.routines[0]?.schedule;
    expect(storeBSchedule?.type === "webhook" && storeBSchedule.webhookUrl).toBe(
      "https://hooks.goat.dev/v1/store_b",
    );
    expect(storeBSchedule?.type === "webhook" && storeBSchedule.secretPreview).toBe("••••••••2222");
    expect(storeBSchedule?.type === "webhook" && storeBSchedule.secret).toBeUndefined();
    expect(storeBSchedule?.type === "webhook" && storeBSchedule.bearerToken).toBeUndefined();

    // Verify new bearer on poll invalidates cached bearer so a later masked poll cannot resurrect the old bearer.
    const storeC = scriptedStore();
    storeC.store.rotateWebhookSecret = vi.fn(async () => ({
      ok: true as const,
      routine: {
        secret: "whsec_c_1",
        secretPreview: "••••••••1010",
        bearerToken: "tok_c_old",
        webhookUrl: "https://hooks.goat.dev/v1/store_c",
        rotatedAt: "2026-12-18T11:01:00.000Z",
      },
    }));
    await act(async () => {
      root?.render(<Probe store={storeC.store} />);
    });
    storeC.lists[0]?.resolve(
      ok([
        routine({
          id: "wh-c",
          lastRunStatus: "never",
          schedule: {
            type: "webhook",
            signatureSet: true,
            webhookUrl: "https://hooks.goat.dev/v1/store_c",
            secretPreview: "••••••••0000",
            captureMode: true,
          },
        }),
      ]),
    );
    await settle();
    await act(async () => {
      await latest?.handleRotateWebhookSecret("wh-c");
    });

    // Poll 1: same URL/preview, but server returns a different bearer token -> old cached credentials cleared.
    await tick();
    storeC.lists[1]?.resolve(
      ok([
        routine({
          id: "wh-c",
          lastRunStatus: "never",
          schedule: {
            type: "webhook",
            signatureSet: true,
            webhookUrl: "https://hooks.goat.dev/v1/store_c",
            secretPreview: "••••••••1010",
            bearerToken: "tok_c_new",
            captureMode: true,
          },
        }),
      ]),
    );
    await settle();

    // Poll 2: server omits bearer -> old tok_c_old must NOT resurface.
    await tick();
    storeC.lists[2]?.resolve(
      ok([
        routine({
          id: "wh-c",
          lastRunStatus: "never",
          schedule: {
            type: "webhook",
            signatureSet: true,
            webhookUrl: "https://hooks.goat.dev/v1/store_c",
            secretPreview: "••••••••1010",
            captureMode: false,
          },
        }),
      ]),
    );
    await settle();
    const afterOmit = latest?.routines[0]?.schedule;
    expect(afterOmit?.type === "webhook" && afterOmit.bearerToken).toBeUndefined();
    expect(afterOmit?.type === "webhook" && afterOmit.secret).toBeUndefined();
  });

  it("seeds one-time create credentials and preserves transient credentials across masked captureMode toggle", async () => {
    const { store, lists } = scriptedStore();
    store.createRoutine = vi.fn(async () => ({
      ok: true as const,
      routine: routine({
        id: "wh-created",
        title: "New hook",
        lastRunStatus: "never",
        schedule: {
          type: "webhook",
          signatureSet: true,
          webhookUrl: "https://hooks.goat.dev/v1/wh_created",
          secret: "whsec_created_once_7777",
          secretPreview: "••••••••7777",
          bearerToken: "tok_created_once_7777",
          captureMode: true,
        },
      }),
    }));
    store.setWebhookCaptureMode = vi.fn(async (_id, captureMode) => ({
      ok: true as const,
      routine: routine({
        id: "wh-created",
        title: "New hook",
        lastRunStatus: "never",
        schedule: {
          type: "webhook",
          signatureSet: true,
          webhookUrl: "https://hooks.goat.dev/v1/wh_created",
          secretPreview: "••••••••7777",
          captureMode,
        },
      }),
    }));
    await mount(store);
    lists[0]?.resolve(ok([]));
    await settle();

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
    const createdSchedule = latest?.routines[0]?.schedule;
    expect(createdSchedule?.type === "webhook" && createdSchedule.secret).toBe("whsec_created_once_7777");
    expect(createdSchedule?.type === "webhook" && createdSchedule.bearerToken).toBe("tok_created_once_7777");

    // Masked poll preserves create-time one-time credentials.
    await tick();
    expect(lists).toHaveLength(2);
    lists[1]?.resolve(
      ok([
        routine({
          id: "wh-created",
          title: "New hook",
          lastRunStatus: "never",
          schedule: {
            type: "webhook",
            signatureSet: true,
            webhookUrl: "https://hooks.goat.dev/v1/wh_created",
            secretPreview: "••••••••7777",
            captureMode: true,
          },
        }),
      ]),
    );
    await settle();
    const afterPoll = latest?.routines[0]?.schedule;
    expect(afterPoll?.type === "webhook" && afterPoll.secret).toBe("whsec_created_once_7777");
    expect(afterPoll?.type === "webhook" && afterPoll.bearerToken).toBe("tok_created_once_7777");

    // Toggling Capture Mode OFF with a masked scheduledTask for the identical URL/preview preserves credentials too.
    await act(async () => {
      await latest?.handleToggleCaptureMode("wh-created", false);
    });
    const afterToggleOff = latest?.routines[0]?.schedule;
    expect(afterToggleOff?.type === "webhook" && afterToggleOff.captureMode).toBe(false);
    expect(afterToggleOff?.type === "webhook" && afterToggleOff.secret).toBe("whsec_created_once_7777");
    expect(afterToggleOff?.type === "webhook" && afterToggleOff.bearerToken).toBe("tok_created_once_7777");
  });

  it("prevents a delayed pre-rotation Capture OFF reply from clobbering a completed Rotate and blocks mid-rotation polls from resurfacing old URL/bearer", async () => {
    const { store, lists } = scriptedStore();
    const pendingCaptureOff = deferred<RoutinesMutationResult<RoutineEntry>>();
    store.setWebhookCaptureMode = vi.fn(() => pendingCaptureOff.promise);

    let rotateCall = 0;
    const pendingSecondRotate = deferred<
      RoutinesMutationResult<{
        secret: string;
        secretPreview: string;
        bearerToken: string;
        webhookUrl: string | null;
        rotatedAt: string;
      }>
    >();
    store.rotateWebhookSecret = vi.fn(() => {
      rotateCall += 1;
      if (rotateCall === 1) {
        return Promise.resolve({
          ok: true as const,
          routine: {
            secret: "whsec_new_rot1",
            secretPreview: "••••••••rot1",
            bearerToken: "tok_new_rot1",
            webhookUrl: "https://hooks.goat.dev/v1/wh_new_rot1",
            rotatedAt: "2026-12-18T11:20:00.000Z",
          },
        });
      }
      return pendingSecondRotate.promise;
    });

    await mount(store);
    lists[0]?.resolve(
      ok([
        routine({
          id: "wh-race",
          title: "Race hook",
          lastRunStatus: "never",
          schedule: {
            type: "webhook",
            signatureSet: true,
            webhookUrl: "https://hooks.goat.dev/v1/wh_old_0",
            secretPreview: "••••••••old0",
            captureMode: true,
          },
        }),
      ]),
    );
    await settle();

    // 1. Start Capture OFF (stays pending), then complete Rotate Secret.
    let capturePromise: Promise<unknown> | undefined;
    await act(async () => {
      capturePromise = latest?.handleToggleCaptureMode("wh-race", false);
    });
    await act(async () => {
      await latest?.handleRotateWebhookSecret("wh-race");
    });

    // 2. Now resolve the earlier Capture OFF with the stale pre-rotation masked task.
    await act(async () => {
      pendingCaptureOff.resolve({
        ok: true,
        routine: routine({
          id: "wh-race",
          title: "Race hook",
          lastRunStatus: "never",
          schedule: {
            type: "webhook",
            signatureSet: true,
            webhookUrl: "https://hooks.goat.dev/v1/wh_old_0",
            secretPreview: "••••••••old0",
            captureMode: false,
          },
        }),
      });
      await capturePromise;
    });
    const afterStaleOff = latest?.routines[0]?.schedule;
    expect(afterStaleOff?.type === "webhook" && afterStaleOff.captureMode).toBe(false);
    expect(afterStaleOff?.type === "webhook" && afterStaleOff.webhookUrl).toBe(
      "https://hooks.goat.dev/v1/wh_new_rot1",
    );
    expect(afterStaleOff?.type === "webhook" && afterStaleOff.secret).toBe("whsec_new_rot1");
    expect(afterStaleOff?.type === "webhook" && afterStaleOff.bearerToken).toBe("tok_new_rot1");
    expect(afterStaleOff?.type === "webhook" && afterStaleOff.secretPreview).toBe("••••••••rot1");

    // 3. Re-enable running state via a running task so polling ticks while a second rotation is pending.
    store.runRoutineNow = vi.fn(async () => ({
      ok: true as const,
      routine: routine({
        id: "wh-race",
        title: "Race hook",
        lastRunStatus: "running",
        schedule: {
          type: "webhook",
          signatureSet: true,
          webhookUrl: "https://hooks.goat.dev/v1/wh_new_rot1",
          secretPreview: "••••••••rot1",
          captureMode: false,
        },
      }),
    }));
    await act(async () => {
      await latest?.handleRunNow("wh-race");
    });

    // Start second rotation (stays pending): URL, secret, and bearer must ALL clear immediately.
    let secondRotatePromise: Promise<unknown> | undefined;
    await act(async () => {
      secondRotatePromise = latest?.handleRotateWebhookSecret("wh-race");
    });
    const whileSecondPending = latest?.routines[0]?.schedule;
    expect(whileSecondPending?.type === "webhook" && whileSecondPending.webhookUrl).toBeNull();
    expect(whileSecondPending?.type === "webhook" && whileSecondPending.secret).toBeNull();
    expect(whileSecondPending?.type === "webhook" && whileSecondPending.bearerToken).toBeNull();

    // A poll that starts AND finishes while rotation is pending must NOT re-enable the prior URL or bearer.
    await tick();
    expect(lists).toHaveLength(2);
    lists[1]?.resolve(
      ok([
        routine({
          id: "wh-race",
          title: "Race hook",
          lastRunStatus: "running",
          schedule: {
            type: "webhook",
            signatureSet: true,
            webhookUrl: "https://hooks.goat.dev/v1/wh_new_rot1",
            secretPreview: "••••••••rot1",
            bearerToken: "tok_new_rot1",
            captureMode: false,
          },
        }),
      ]),
    );
    await settle();
    const afterMidPoll = latest?.routines[0]?.schedule;
    expect(afterMidPoll?.type === "webhook" && afterMidPoll.webhookUrl).toBeNull();
    expect(afterMidPoll?.type === "webhook" && afterMidPoll.secret).toBeNull();
    expect(afterMidPoll?.type === "webhook" && afterMidPoll.bearerToken).toBeNull();

    // Resolve second rotation with no new webhookUrl -> previousUrl is preserved alongside new secret.
    await act(async () => {
      pendingSecondRotate.resolve({
        ok: true,
        routine: {
          secret: "whsec_new_rot2",
          secretPreview: "••••••••rot2",
          bearerToken: "tok_new_rot2",
          webhookUrl: null,
          rotatedAt: "2026-12-18T11:25:00.000Z",
        },
      });
      await secondRotatePromise;
    });
    const afterSecondRotate = latest?.routines[0]?.schedule;
    expect(afterSecondRotate?.type === "webhook" && afterSecondRotate.webhookUrl).toBe(
      "https://hooks.goat.dev/v1/wh_new_rot1",
    );
    expect(afterSecondRotate?.type === "webhook" && afterSecondRotate.secret).toBe("whsec_new_rot2");
    expect(afterSecondRotate?.type === "webhook" && afterSecondRotate.bearerToken).toBe("tok_new_rot2");
  });

  it("preserves new credentials when Capture OFF starts during Rotate and resolves after Rotate, and keeps store B rotating marker isolated from store A", async () => {
    const storeA = scriptedStore();
    const pendingRotateA = deferred<
      RoutinesMutationResult<{
        secret: string;
        secretPreview: string;
        bearerToken: string;
        webhookUrl: string;
        rotatedAt: string;
      }>
    >();
    const pendingCaptureOffA = deferred<RoutinesMutationResult<RoutineEntry>>();
    storeA.store.rotateWebhookSecret = vi.fn(() => pendingRotateA.promise);
    storeA.store.setWebhookCaptureMode = vi.fn(() => pendingCaptureOffA.promise);

    await mount(storeA.store);
    storeA.lists[0]?.resolve(
      ok([
        routine({
          id: "wh-rev",
          title: "Reverse order hook",
          lastRunStatus: "never",
          schedule: {
            type: "webhook",
            signatureSet: true,
            webhookUrl: "https://hooks.goat.dev/v1/rev_old",
            secretPreview: "••••••••old0",
            captureMode: true,
          },
        }),
      ]),
    );
    await settle();

    // Reverse overlapping order: Rotate starts -> Capture OFF starts while Rotate is pending -> Rotate finishes -> Capture OFF finishes with pre-rotation snapshot.
    let rotatePromiseA: Promise<unknown> | undefined;
    let capturePromiseA: Promise<unknown> | undefined;
    await act(async () => {
      rotatePromiseA = latest?.handleRotateWebhookSecret("wh-rev");
    });
    await act(async () => {
      capturePromiseA = latest?.handleToggleCaptureMode("wh-rev", false);
    });
    await act(async () => {
      pendingRotateA.resolve({
        ok: true,
        routine: {
          secret: "whsec_rev_new",
          secretPreview: "••••••••new9",
          bearerToken: "tok_rev_new",
          webhookUrl: "https://hooks.goat.dev/v1/rev_new",
          rotatedAt: "2026-12-18T11:30:00.000Z",
        },
      });
      await rotatePromiseA;
    });
    await act(async () => {
      pendingCaptureOffA.resolve({
        ok: true,
        routine: routine({
          id: "wh-rev",
          title: "Reverse order hook",
          lastRunStatus: "never",
          schedule: {
            type: "webhook",
            signatureSet: true,
            webhookUrl: "https://hooks.goat.dev/v1/rev_old",
            secretPreview: "••••••••old0",
            captureMode: false,
          },
        }),
      });
      await capturePromiseA;
    });
    const afterReverse = latest?.routines[0]?.schedule;
    expect(afterReverse?.type === "webhook" && afterReverse.captureMode).toBe(false);
    expect(afterReverse?.type === "webhook" && afterReverse.webhookUrl).toBe(
      "https://hooks.goat.dev/v1/rev_new",
    );
    expect(afterReverse?.type === "webhook" && afterReverse.secret).toBe("whsec_rev_new");
    expect(afterReverse?.type === "webhook" && afterReverse.bearerToken).toBe("tok_rev_new");
    expect(afterReverse?.type === "webhook" && afterReverse.secretPreview).toBe("••••••••new9");

    // Cross-store pending rotation marker isolation: Store A pending rotate + swap to Store B + Store B pending rotate -> Store A resolves must NOT clear Store B's rotating marker.
    const store1 = scriptedStore();
    const store2 = scriptedStore();
    const rot1 = deferred<
      RoutinesMutationResult<{
        secret: string;
        secretPreview: string;
        bearerToken: string;
        webhookUrl: string;
        rotatedAt: string;
      }>
    >();
    const rot2 = deferred<
      RoutinesMutationResult<{
        secret: string;
        secretPreview: string;
        bearerToken: string;
        webhookUrl: string;
        rotatedAt: string;
      }>
    >();
    store1.store.rotateWebhookSecret = vi.fn(() => rot1.promise);
    store2.store.rotateWebhookSecret = vi.fn(() => rot2.promise);

    await act(async () => {
      root?.render(<Probe store={store1.store} />);
    });
    store1.lists[0]?.resolve(
      ok([
        routine({
          id: "wh-iso",
          lastRunStatus: "running",
          schedule: {
            type: "webhook",
            signatureSet: true,
            webhookUrl: "https://hooks.goat.dev/v1/iso_a",
            secretPreview: "••••••••aaaa",
          },
        }),
      ]),
    );
    await settle();

    let rot1Promise: Promise<unknown> | undefined;
    await act(async () => {
      rot1Promise = latest?.handleRotateWebhookSecret("wh-iso");
    });

    await act(async () => {
      root?.render(<Probe store={store2.store} />);
    });
    store2.lists[0]?.resolve(
      ok([
        routine({
          id: "wh-iso",
          lastRunStatus: "running",
          schedule: {
            type: "webhook",
            signatureSet: true,
            webhookUrl: "https://hooks.goat.dev/v1/iso_b",
            secretPreview: "••••••••bbbb",
            bearerToken: "tok_iso_b_old",
          },
        }),
      ]),
    );
    await settle();

    // Start Store B rotation (both Store A and Store B have rotateGen = 1).
    await act(async () => {
      void latest?.handleRotateWebhookSecret("wh-iso");
    });

    // Resolve Store A rotation -> must NOT delete Store B's rotating marker.
    await act(async () => {
      rot1.resolve({
        ok: true,
        routine: {
          secret: "whsec_iso_a_new",
          secretPreview: "••••••••1111",
          bearerToken: "tok_iso_a_new",
          webhookUrl: "https://hooks.goat.dev/v1/iso_a_new",
          rotatedAt: "2026-12-18T11:31:00.000Z",
        },
      });
      await rot1Promise;
    });

    // Next poll on Store B while B is still rotating must STILL strip B's old URL & bearer.
    await tick();
    expect(store2.lists).toHaveLength(2);
    store2.lists[1]?.resolve(
      ok([
        routine({
          id: "wh-iso",
          lastRunStatus: "running",
          schedule: {
            type: "webhook",
            signatureSet: true,
            webhookUrl: "https://hooks.goat.dev/v1/iso_b",
            secretPreview: "••••••••bbbb",
            bearerToken: "tok_iso_b_old",
          },
        }),
      ]),
    );
    await settle();
    const storeBMidPoll = latest?.routines[0]?.schedule;
    expect(storeBMidPoll?.type === "webhook" && storeBMidPoll.webhookUrl).toBeNull();
    expect(storeBMidPoll?.type === "webhook" && storeBMidPoll.bearerToken).toBeNull();
    expect(storeBMidPoll?.type === "webhook" && storeBMidPoll.secret).toBeNull();
  });
});

