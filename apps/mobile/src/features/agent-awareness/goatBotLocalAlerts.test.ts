import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import * as DateTime from "effect/DateTime";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  platform: { OS: "ios" as "ios" | "android", Version: 34 },
  appState: { currentState: "active" as string, listeners: [] as Array<(state: string) => void> },
  permission: { granted: false, status: "undetermined", canAskAgain: true },
  store: new Map<string, string>(),
  channels: { ready: Promise.resolve(true) as Promise<boolean> },
  getPermissionsAsync: vi.fn(),
  requestPermissionsAsync: vi.fn(),
  scheduleNotificationAsync: vi.fn(async () => "id"),
  postAndroidLocalAlert: vi.fn(() => false),
  pushes: { value: false },
  alertSinks: new Map<string, (alert: unknown) => void>(),
  watchGoatBotAttention: vi.fn((_input: unknown) => () => {}),
}));

vi.mock("react-native", () => ({
  Platform: mocks.platform,
  AppState: {
    get currentState() {
      return mocks.appState.currentState;
    },
    addEventListener: (_event: string, listener: (state: string) => void) => {
      mocks.appState.listeners.push(listener);
      return { remove: () => mocks.appState.listeners.splice(mocks.appState.listeners.indexOf(listener), 1) };
    },
  },
}));
vi.mock("expo-notifications", () => ({
  getPermissionsAsync: mocks.getPermissionsAsync,
  requestPermissionsAsync: mocks.requestPermissionsAsync,
  scheduleNotificationAsync: mocks.scheduleNotificationAsync,
  AndroidImportance: { DEFAULT: 3, HIGH: 4 },
  AndroidNotificationVisibility: { PRIVATE: 0 },
}));
vi.mock("@goat2/client-runtime/goatBot", () => ({
  allowsGoatBotAlert: () => true,
  attentionCursorKey: (id: string) => "cursor_" + id,
  goatBotAttentionTitle: () => "title",
  watchGoatBotAttention: mocks.watchGoatBotAttention,
}));
vi.mock("../../persistence/namespaced-secure-store", () => ({
  secureStore: {
    getItem: async (key: string) => mocks.store.get(key) ?? null,
    setItem: async (key: string, value: string) => void mocks.store.set(key, value),
  },
}));
vi.mock("./androidNotifications", () => ({ postAndroidLocalAlert: mocks.postAndroidLocalAlert }));
vi.mock("./pushChannelsReady", () => ({ pushChannelsReadyWithin: () => mocks.channels.ready }));
vi.mock("./penPushRuntime", () => ({ machinePushesToThisPhone: async () => mocks.pushes.value }));
// The computer's alert stream (hostPhoneAlerts.ts): the test delivers alerts as the session would.
vi.mock("./hostPhoneAlerts", async () => {
  const { parsePhoneAlert } = await import("./phoneAlerts");
  return {
    watchHostPhoneAlerts: (_registry: unknown, environmentId: string, onAlert: (alert: unknown) => void) => {
      mocks.alertSinks.set(environmentId, (frame) => {
        const alert = parsePhoneAlert(frame);
        if (alert !== null) onAlert(alert);
      });
      return () => mocks.alertSinks.delete(environmentId);
    },
  };
});

const atoms = vi.hoisted(() => ({}) as {
  connected: Atom.Writable<ReadonlyArray<string>>;
  preferences: Atom.Writable<unknown>;
  shells: Atom.Writable<ReadonlyArray<unknown>>;
  capabilities: Atom.Writable<Record<string, unknown> | null>;
  shellState: Atom.Writable<{ readonly status: string }>;
  attentionAllowed: Atom.Writable<boolean>;
});

vi.mock("../../state/presentation", async () => {
  const { Atom } = await import("effect/reactivity");
  atoms.connected = Atom.make<ReadonlyArray<string>>([]);
  atoms.capabilities = Atom.make<Record<string, unknown> | null>({});
  const presentation = Atom.make((get) => {
    const capabilities = get(atoms.capabilities);
    return capabilities === null ? null : { serverConfig: { environment: { capabilities } } };
  });
  return {
    connectedEnvironmentIdsAtom: atoms.connected,
    environmentPresentations: { presentationAtom: () => presentation },
  };
});
vi.mock("../../state/preferences", async () => {
  const { Atom, AsyncResult } = await import("effect/reactivity");
  atoms.preferences = Atom.make<unknown>(AsyncResult.success({}));
  return {
    mobilePreferencesAtom: atoms.preferences,
    lockScreenPreviewOf: (preferences: AsyncResult.AsyncResult<{ goatBotLockScreenPreview?: string }, unknown>) =>
      AsyncResult.isSuccess(preferences) && preferences.value.goatBotLockScreenPreview === "full" ? "full" : "safe_generic",
  };
});
vi.mock("../../state/threads", async () => {
  const { Atom } = await import("effect/reactivity");
  atoms.shells = Atom.make<ReadonlyArray<unknown>>([]);
  type Shell = { readonly environmentId: string; readonly id: string };
  return {
    environmentThreadShells: {
      quietThreadShellsAtom: atoms.shells,
      quietThreadShellAtom: (ref: { readonly environmentId: string; readonly threadId: string }) =>
        Atom.make(
          (get) =>
            (get(atoms.shells) as ReadonlyArray<Shell>).find(
              (shell) => shell.environmentId === ref.environmentId && shell.id === ref.threadId,
            ) ?? null,
        ),
    },
  };
});
vi.mock("../../state/shell", async () => {
  const { Atom } = await import("effect/reactivity");
  atoms.shellState = Atom.make({ status: "live" });
  return { environmentShell: { stateValueAtom: () => atoms.shellState } };
});
vi.mock("../../state/server", async () => {
  const { Atom } = await import("effect/reactivity");
  const feed = Atom.make(null);
  return { serverEnvironment: { decisionFeed: () => feed } };
});
vi.mock("../../state/channels", async () => {
  const { Atom } = await import("effect/reactivity");
  atoms.attentionAllowed = Atom.make(false);
  return { channelEnvironment: { listBotAttention: { permissionAtom: () => atoms.attentionAllowed } } };
});

// Loaded here so the test atoms exist whichever of these the code under test reads.
import "../../state/presentation";
import "../../state/preferences";
import "../../state/threads";
import "../../state/shell";
import { startMobileBotAttention } from "./goatBotLocalAlerts";
import { resetClaimedAlertEventsForTests } from "./phoneAlerts";

const ENV = "env-1";

function deliver(frame: unknown) {
  const sink = mocks.alertSinks.get(ENV);
  if (sink === undefined) throw new Error("the phone is not reading the computer's alerts");
  sink(frame);
}

async function settle() {
  for (let i = 0; i < 30; i++) await Promise.resolve();
}

function shell(
  id: string,
  source: {
    readonly pendingRequestId?: string;
    readonly completedAt?: string;
    readonly startedAt?: string;
    readonly status?: string;
    readonly botSession?: boolean;
    readonly archived?: boolean;
    readonly unread?: boolean;
    readonly answer?: string;
  } = {},
) {
  return {
    environmentId: ENV,
    id,
    title: "Thread " + id,
    sideChatOf: null,
    archivedAt: source.archived ? "2026-12-11T00:00:00Z" : null,
    // As the GOAT 2 projection reports them: an unread card marks its completion unread, a read one carries none.
    notificationCompletedAt: null,
    markedUnreadCompletionAt: source.unread ? "2026-12-11T00:05:00Z" : null,
    lastVisitedAt: "2026-12-10T00:00:00Z",
    lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: id },
    source: {
      status: source.status ?? "idle",
      ...(source.botSession ? { botSession: true, botId: "main" } : {}),
      latestAnswerExcerpt: source.answer ?? "",
      latestRunCompletedAt: source.completedAt ? DateTime.makeUnsafe(source.completedAt) : null,
      activityRunStartedAt: source.startedAt ? DateTime.makeUnsafe(source.startedAt) : null,
      pendingRuntimeRequest: source.pendingRequestId
        ? { id: source.pendingRequestId, kind: "approval", createdAt: DateTime.makeUnsafe("2026-12-11T00:00:00Z") }
        : null,
    },
  };
}

let registry: AtomRegistry.AtomRegistry;
let stop: (() => void) | undefined;

beforeEach(() => {
  registry = AtomRegistry.make();
  mocks.platform.OS = "ios";
  mocks.appState.currentState = "active";
  mocks.appState.listeners.length = 0;
  mocks.permission = { granted: false, status: "undetermined", canAskAgain: true };
  mocks.store.clear();
  resetClaimedAlertEventsForTests();
  mocks.pushes.value = false;
  mocks.channels.ready = Promise.resolve(true);
  mocks.getPermissionsAsync.mockReset().mockImplementation(async () => ({ ...mocks.permission }));
  mocks.requestPermissionsAsync.mockReset().mockImplementation(async () => {
    mocks.permission = { granted: true, status: "granted", canAskAgain: true };
    return { ...mocks.permission };
  });
  mocks.scheduleNotificationAsync.mockClear();
  mocks.postAndroidLocalAlert.mockClear();
  mocks.watchGoatBotAttention.mockClear();
});

afterEach(() => {
  stop?.();
  stop = undefined;
  vi.useRealTimers();
});

function start() {
  stop = startMobileBotAttention(registry);
}

describe("the first OS notification prompt on a paired phone", () => {
  it("asks once when a paired computer connects and the person was never asked, and never again on later launches", async () => {
    start();
    await settle();
    expect(mocks.requestPermissionsAsync).not.toHaveBeenCalled();

    registry.set(atoms.connected, [ENV]);
    await settle();
    expect(mocks.requestPermissionsAsync).toHaveBeenCalledTimes(1);

    // Next launch: the person said no this time; the phone never asks again by itself.
    stop?.();
    mocks.permission = { granted: false, status: "undetermined", canAskAgain: true };
    registry = AtomRegistry.make();
    registry.set(atoms.connected, [ENV]);
    start();
    await settle();
    expect(mocks.requestPermissionsAsync).toHaveBeenCalledTimes(1);
  });

  it("does not ask while bot alerts on this device are off, or after the person already answered", async () => {
    registry.set(atoms.preferences, AsyncResult.success({ goatBotLocalAlerts: false }));
    registry.set(atoms.connected, [ENV]);
    start();
    await settle();
    expect(mocks.requestPermissionsAsync).not.toHaveBeenCalled();
    stop?.();

    registry = AtomRegistry.make();
    registry.set(atoms.preferences, AsyncResult.success({}));
    registry.set(atoms.connected, [ENV]);
    mocks.permission = { granted: false, status: "denied", canAskAgain: false };
    start();
    await settle();
    expect(mocks.requestPermissionsAsync).not.toHaveBeenCalled();
  });

  it("on Android asks only after the notification channels exist", async () => {
    mocks.platform.OS = "android";
    let created!: (ok: boolean) => void;
    mocks.channels.ready = new Promise<boolean>((resolve) => (created = resolve));
    registry.set(atoms.preferences, AsyncResult.success({}));
    registry.set(atoms.connected, [ENV]);
    start();
    await settle();
    expect(mocks.requestPermissionsAsync).not.toHaveBeenCalled();
    created(true);
    await settle();
    expect(mocks.requestPermissionsAsync).toHaveBeenCalledTimes(1);
  });

  it("waits for the app to be in front before asking", async () => {
    mocks.appState.currentState = "background";
    registry.set(atoms.preferences, AsyncResult.success({}));
    registry.set(atoms.connected, [ENV]);
    start();
    await settle();
    expect(mocks.requestPermissionsAsync).not.toHaveBeenCalled();
    mocks.appState.currentState = "active";
    for (const listener of [...mocks.appState.listeners]) listener("active");
    await settle();
    expect(mocks.requestPermissionsAsync).toHaveBeenCalledTimes(1);
  });
});

describe("alerts a GOAT 2 computer decides", () => {
  const ask = (patch: Partial<Record<string, unknown>> = {}) => ({
    eventId: "evt-1",
    kind: "needs_you",
    threadId: "t1",
    requestId: "req-1",
    viaPush: false,
    ...patch,
  });

  beforeEach(() => {
    mocks.permission = { granted: true, status: "granted", canAskAgain: true };
    mocks.store.set("goat.notifications.permission-prompted", "1");
    registry.set(atoms.preferences, AsyncResult.success({}));
    registry.set(atoms.capabilities, {});
    registry.set(atoms.shells, [
      shell("t1", { answer: "```sh\nls\n```\n**Build** fixed in [PR #12](https://example.test/12)\nDetails" }),
      shell("t2", { botSession: true }),
    ]);
    registry.set(atoms.connected, [ENV]);
    // Out of the app: alerts show (in the app nothing drops over it, below).
    mocks.appState.currentState = "background";
  });

  it("by default shows each alert the computer lets through as GOAT and a fixed text, with opaque ids as data", async () => {
    start();
    await settle();
    deliver(ask({ preview: "Merge PR #12 now?" }));
    await settle();
    expect(mocks.scheduleNotificationAsync).toHaveBeenCalledTimes(1);
    expect(mocks.scheduleNotificationAsync).toHaveBeenCalledWith({
      identifier: "local-" + ENV + "-evt-1",
      content: {
        title: "GOAT",
        body: "Needs your attention",
        data: {
          v: 1,
          kind: "needs_you",
          eventId: "evt-1",
          environmentId: ENV,
          threadId: "t1",
          local: true,
          requestId: "req-1",
        },
      },
      trigger: null,
    });
  });

  it("with full previews on this device, heads an alert with the thread and its status over the computer's preview", async () => {
    registry.set(atoms.preferences, AsyncResult.success({ goatBotLockScreenPreview: "full" }));
    start();
    await settle();
    deliver(ask({ preview: "Merge PR #12 now?" }));
    await settle();
    expect(mocks.scheduleNotificationAsync).toHaveBeenCalledWith(
      expect.objectContaining({
        content: expect.objectContaining({ title: "Thread t1 · Needs you", body: "Merge PR #12 now?" }),
      }),
    );
  });

  it("posts a bot reply through the Android bot replies channel, under the push's collapse id", async () => {
    mocks.platform.OS = "android";
    registry.set(atoms.preferences, AsyncResult.success({ goatBotLockScreenPreview: "full" }));
    start();
    await settle();
    deliver(
      ask({ eventId: "evt-2", kind: "bot_reply", threadId: "t2", botId: "main", requestId: undefined, preview: "PR is open" }),
    );
    await settle();
    expect(mocks.scheduleNotificationAsync).toHaveBeenCalledWith(
      expect.objectContaining({
        content: expect.objectContaining({
          title: "Thread t2 · Replied",
          body: "PR is open",
          data: expect.objectContaining({ kind: "bot_reply", threadId: "t2", botId: "main" }),
        }),
        identifier: "goat-bot-reply",
        trigger: { channelId: "bot_replies" },
      }),
    );
  });

  it("with full previews but no preview from the computer, never fills in the answer this phone holds", async () => {
    registry.set(atoms.preferences, AsyncResult.success({ goatBotLockScreenPreview: "full" }));
    start();
    await settle();
    deliver(ask({ eventId: "evt-done", kind: "turn_completed", requestId: undefined }));
    await settle();
    deliver(ask({ eventId: "evt-ask" }));
    await settle();
    const contents = (mocks.scheduleNotificationAsync.mock.calls as unknown as Array<[{ content: unknown }]>).map(
      ([request]) => request.content,
    );
    expect(contents).toEqual([
      expect.objectContaining({ title: "Thread t1 · Finished", body: "" }),
      expect.objectContaining({ title: "Thread t1 · Needs you", body: "" }),
    ]);
  });

  it("words GOAT Bot attention alerts generically and keeps only opaque ids, never the request object", async () => {
    registry.set(atoms.capabilities, { goatBotAttention: true });
    registry.set(atoms.attentionAllowed, true);
    start();
    await settle();
    const [input] = mocks.watchGoatBotAttention.mock.calls.at(-1) as unknown as [
      { present: (event: unknown, mode: unknown, active: () => boolean) => Promise<void> },
    ];
    const request = { requestId: "req-7", threadId: "thr_worker", host: "build-mac", kind: "runtime" };
    await input.present(
      { eventId: "att-q", botId: "main", taskId: "task-1", kind: "question", generation: 3, request, botName: "Scout" },
      "all",
      () => true,
    );
    expect(mocks.scheduleNotificationAsync).toHaveBeenCalledWith({
      identifier: ENV + ":att-q",
      content: {
        title: "GOAT",
        body: "Needs your attention",
        data: {
          kind: "goat-bot-attention",
          environmentId: ENV,
          botId: "main",
          taskId: "task-1",
          generation: 3,
          requestId: "req-7",
          threadId: "thr_worker",
        },
      },
      trigger: null,
    });
    expect(JSON.stringify(mocks.scheduleNotificationAsync.mock.calls)).not.toContain("build-mac");
    // Full previews bring the bot's heading back; the data stays the same opaque ids.
    registry.set(atoms.preferences, AsyncResult.success({ goatBotLockScreenPreview: "full" }));
    await input.present(
      { eventId: "att-f", botId: "main", taskId: "task-1", kind: "finished", generation: 3, requestId: "req-8" },
      "all",
      () => true,
    );
    expect(mocks.scheduleNotificationAsync).toHaveBeenLastCalledWith({
      identifier: ENV + ":att-f",
      content: {
        title: "title",
        data: {
          kind: "goat-bot-attention",
          environmentId: ENV,
          botId: "main",
          taskId: "task-1",
          generation: 3,
          requestId: "req-8",
        },
      },
      trigger: null,
    });
  });

  it("posts the generic line through the native Android path, which has a title only", async () => {
    mocks.platform.OS = "android";
    mocks.postAndroidLocalAlert.mockReturnValueOnce(true);
    registry.set(atoms.capabilities, { goatBotAttention: true });
    registry.set(atoms.attentionAllowed, true);
    start();
    await settle();
    const [input] = mocks.watchGoatBotAttention.mock.calls.at(-1) as unknown as [
      { present: (event: unknown, mode: unknown, active: () => boolean) => Promise<void> },
    ];
    await input.present(
      { eventId: "att-a", botId: "main", taskId: "task-2", kind: "question", generation: 1, botName: "Scout" },
      "all",
      () => true,
    );
    expect(mocks.postAndroidLocalAlert).toHaveBeenCalledWith(
      ENV + ":att-a",
      "GOAT · Needs your attention",
      expect.not.objectContaining({ request: expect.anything() }),
    );
    expect(mocks.scheduleNotificationAsync).not.toHaveBeenCalled();
  });

  it("drops nothing over the app while it is in front, for any alert, and shows them once it is left", async () => {
    mocks.appState.currentState = "active";
    start();
    await settle();
    for (const kind of ["bot_reply", "turn_completed", "turn_failed", "needs_you"]) {
      deliver(ask({ eventId: "evt-in-" + kind, kind, botId: "main" }));
    }
    await settle();
    expect(mocks.scheduleNotificationAsync).not.toHaveBeenCalled();
    mocks.appState.currentState = "background";
    deliver(ask({ eventId: "evt-away", kind: "bot_reply", threadId: "t2", botId: "main", requestId: undefined }));
    await settle();
    expect(mocks.scheduleNotificationAsync).toHaveBeenCalledTimes(1);
  });

  it("drops no GOAT Bot attention alert over the app either", async () => {
    registry.set(atoms.capabilities, { goatBotAttention: true });
    registry.set(atoms.attentionAllowed, true);
    start();
    await settle();
    const [input] = mocks.watchGoatBotAttention.mock.calls.at(-1) as unknown as [
      { present: (event: unknown, mode: unknown, active: () => boolean) => Promise<void> },
    ];
    const event = { eventId: "att-1", botId: "main", taskId: "task", kind: "result", generation: 1 };
    mocks.appState.currentState = "active";
    await input.present(event, "all", () => true);
    expect(mocks.scheduleNotificationAsync).not.toHaveBeenCalled();
    mocks.appState.currentState = "background";
    await input.present({ ...event, eventId: "att-2" }, "all", () => true);
    expect(mocks.scheduleNotificationAsync).toHaveBeenCalledTimes(1);
  });

  it("leaves an alert to the push only in the background with a registration, and shows the computer's fallback", async () => {
    start();
    await settle();
    const shown = () =>
      (mocks.scheduleNotificationAsync.mock.calls as unknown as Array<[{ content: { data: { eventId: string } } }]>).map(
        ([request]) => request.content.data.eventId,
      );
    mocks.appState.currentState = "background";
    mocks.pushes.value = true;
    // The push reaches this phone: it shows the alert.
    deliver(ask({ eventId: "evt-pushed", viaPush: true }));
    await settle();
    // The computer does not push this one: the phone shows it.
    deliver(ask({ eventId: "evt-local", viaPush: false }));
    await settle();
    // The push missed a device: the computer resends the same event without push, and the phone shows it once.
    deliver(ask({ eventId: "evt-pushed", viaPush: false }));
    await settle();
    deliver(ask({ eventId: "evt-pushed", viaPush: false }));
    await settle();
    // Not registered with that relay: the phone shows it.
    mocks.pushes.value = false;
    deliver(ask({ eventId: "evt-unregistered", viaPush: true }));
    await settle();
    // In front: nothing drops over the app; the app shows it live.
    mocks.pushes.value = true;
    mocks.appState.currentState = "active";
    deliver(ask({ eventId: "evt-front", viaPush: true }));
    await settle();
    expect(shown()).toEqual(["evt-local", "evt-pushed", "evt-unregistered"]);
  });

  it("stays quiet without OS permission, with bot alerts on this device off, or for a frame it does not understand", async () => {
    start();
    await settle();
    mocks.permission = { granted: false, status: "denied", canAskAgain: false };
    deliver(ask());
    await settle();
    mocks.permission = { granted: true, status: "granted", canAskAgain: true };
    registry.set(atoms.preferences, AsyncResult.success({ goatBotLocalAlerts: false }));
    deliver(ask({ eventId: "evt-off" }));
    await settle();
    registry.set(atoms.preferences, AsyncResult.success({}));
    deliver(ask({ eventId: "evt-odd", kind: "dismiss" }));
    await settle();
    expect(mocks.scheduleNotificationAsync).not.toHaveBeenCalled();
  });

  it("leaves computers that serve the older bot attention feed to that feed, and stops reading a computer that leaves", async () => {
    registry.set(atoms.capabilities, { goatBotAttention: true });
    start();
    await settle();
    expect(mocks.alertSinks.has(ENV)).toBe(false);
    registry.set(atoms.capabilities, {});
    await settle();
    expect(mocks.alertSinks.has(ENV)).toBe(true);
    registry.set(atoms.connected, []);
    await settle();
    expect(mocks.alertSinks.has(ENV)).toBe(false);
  });
});
