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
  watchGoatBotAttention: vi.fn(() => () => {}),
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
  return { mobilePreferencesAtom: atoms.preferences };
});
vi.mock("../../state/threads", async () => {
  const { Atom } = await import("effect/reactivity");
  atoms.shells = Atom.make<ReadonlyArray<unknown>>([]);
  return { environmentThreadShells: { quietThreadShellsAtom: atoms.shells } };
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
  const denied = Atom.make(false);
  return { channelEnvironment: { listBotAttention: { permissionAtom: () => denied } } };
});

// Loaded here so the test atoms exist whichever of these the code under test reads.
import "../../state/presentation";
import "../../state/preferences";
import "../../state/threads";
import "../../state/shell";
import { startMobileBotAttention } from "./goatBotLocalAlerts";
import { resetClaimedAlertEventsForTests } from "./phoneAlerts";
import { markBotChatOnScreen, resetBotChatOnScreenForTests } from "./botChatOnScreen";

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
  resetBotChatOnScreenForTests();
  mocks.pushes.value = false;
  mocks.channels.ready = Promise.resolve(true);
  mocks.getPermissionsAsync.mockReset().mockImplementation(async () => ({ ...mocks.permission }));
  mocks.requestPermissionsAsync.mockReset().mockImplementation(async () => {
    mocks.permission = { granted: true, status: "granted", canAskAgain: true };
    return { ...mocks.permission };
  });
  mocks.scheduleNotificationAsync.mockClear();
  mocks.postAndroidLocalAlert.mockClear();
});

afterEach(() => {
  stop?.();
  stop = undefined;
  vi.useRealTimers();
});

function start() {
  stop = startMobileBotAttention(registry, () => false);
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
    registry.set(atoms.shells, [shell("t1"), shell("t2", { botSession: true })]);
    registry.set(atoms.connected, [ENV]);
  });

  it("shows each alert the computer lets through as a push doorbell with the thread's title", async () => {
    start();
    await settle();
    deliver(ask());
    await settle();
    expect(mocks.scheduleNotificationAsync).toHaveBeenCalledTimes(1);
    expect(mocks.scheduleNotificationAsync).toHaveBeenCalledWith({
      identifier: "local-" + ENV + "-evt-1",
      content: {
        title: "Needs you",
        body: "Thread t1",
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

  it("posts a bot reply through the Android bot replies channel, under the push's collapse id", async () => {
    mocks.platform.OS = "android";
    start();
    await settle();
    deliver(ask({ eventId: "evt-2", kind: "bot_reply", threadId: "t2", botId: "main", requestId: undefined }));
    await settle();
    expect(mocks.scheduleNotificationAsync).toHaveBeenCalledWith(
      expect.objectContaining({
        content: expect.objectContaining({
          title: "Bot replied",
          data: expect.objectContaining({ kind: "bot_reply", threadId: "t2", botId: "main" }),
        }),
        identifier: "goat-bot-reply",
        trigger: { channelId: "bot_replies" },
      }),
    );
  });

  it("stays quiet for the bot conversation being read in front, and shows other threads and the same one in the background", async () => {
    start();
    await settle();
    const release = markBotChatOnScreen(ENV, "t2");
    deliver(ask({ eventId: "evt-read", kind: "bot_reply", threadId: "t2", botId: "main", requestId: undefined }));
    await settle();
    expect(mocks.scheduleNotificationAsync).not.toHaveBeenCalled();
    deliver(ask({ eventId: "evt-other", kind: "bot_reply", threadId: "t1", botId: "main", requestId: undefined }));
    await settle();
    expect(mocks.scheduleNotificationAsync).toHaveBeenCalledTimes(1);
    mocks.appState.currentState = "background";
    deliver(ask({ eventId: "evt-away", kind: "bot_reply", threadId: "t2", botId: "main", requestId: undefined }));
    await settle();
    expect(mocks.scheduleNotificationAsync).toHaveBeenCalledTimes(2);
    release();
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
    // In front: the phone shows it, and the foreground handler hides the push that repeats it.
    mocks.pushes.value = true;
    mocks.appState.currentState = "active";
    deliver(ask({ eventId: "evt-front", viaPush: true }));
    await settle();
    // The same event again (a reconnect replay): shown once.
    deliver(ask({ eventId: "evt-front", viaPush: true }));
    await settle();
    expect(shown()).toEqual(["evt-local", "evt-pushed", "evt-unregistered", "evt-front"]);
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
