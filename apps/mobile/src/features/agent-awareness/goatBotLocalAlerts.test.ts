import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import * as DateTime from "effect/DateTime";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  platform: { OS: "ios" as "ios" | "android", Version: 34 },
  appState: { currentState: "active" as string, listeners: [] as Array<(state: string) => void> },
  permission: { granted: false, status: "undetermined", canAskAgain: true },
  store: new Map<string, string>(),
  channels: { ready: Promise.resolve(true) as Promise<boolean> },
  hostSettings: {
    value: {
      notifications: {
        turnCompleteMode: "unfocused",
        phoneOnlyWhenAway: true,
        awayAfterSecs: 60,
        heldEscalationSecs: 30,
        muteExemptNeedsYou: true,
      },
      goatBotAlerts: "needs_you_and_results",
    } as unknown,
  },
  getPermissionsAsync: vi.fn(),
  requestPermissionsAsync: vi.fn(),
  scheduleNotificationAsync: vi.fn(async () => "id"),
  postAndroidLocalAlert: vi.fn(() => false),
  pushes: { value: false },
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
vi.mock("./hostNotificationSettingsReader", () => ({
  readHostNotificationSettings: async () => mocks.hostSettings.value,
}));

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

const ENV = "env-1";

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
  mocks.pushes.value = false;
  mocks.hostSettings.value = {
    notifications: {
      turnCompleteMode: "unfocused",
      phoneOnlyWhenAway: true,
      awayAfterSecs: 60,
      heldEscalationSecs: 30,
      muteExemptNeedsYou: true,
    },
    goatBotAlerts: "needs_you_and_results",
  };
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

describe("local alerts from a GOAT 2 computer", () => {
  beforeEach(() => {
    mocks.permission = { granted: true, status: "granted", canAskAgain: true };
    mocks.store.set("goat.notifications.permission-prompted", "1");
    registry.set(atoms.preferences, AsyncResult.success({}));
    registry.set(atoms.capabilities, {});
    registry.set(atoms.shells, [shell("t1"), shell("t2", { botSession: true, completedAt: "2026-12-11T00:00:00Z" })]);
    registry.set(atoms.connected, [ENV]);
  });

  it("posts a needs-you alert when a thread starts waiting on the person, once per request, never for what was already waiting", async () => {
    registry.set(atoms.shells, [shell("t1"), shell("t3", { pendingRequestId: "old" })]);
    start();
    await settle();
    expect(mocks.scheduleNotificationAsync).not.toHaveBeenCalled();

    registry.set(atoms.shells, [shell("t1", { pendingRequestId: "req-1" }), shell("t3", { pendingRequestId: "old" })]);
    await settle();
    registry.set(atoms.shells, [shell("t1", { pendingRequestId: "req-1" }), shell("t3", { pendingRequestId: "old" })]);
    await settle();
    expect(mocks.scheduleNotificationAsync).toHaveBeenCalledTimes(1);
    expect(mocks.scheduleNotificationAsync).toHaveBeenCalledWith(
      expect.objectContaining({
        content: expect.objectContaining({
          body: "Thread t1",
          data: expect.objectContaining({ v: 1, kind: "needs_you", environmentId: ENV, threadId: "t1" }),
        }),
        trigger: null,
      }),
    );
  });

  it("posts a bot reply when a bot finishes, on Android through the bot replies channel", async () => {
    mocks.platform.OS = "android";
    start();
    await settle();
    registry.set(atoms.shells, [
      shell("t1"),
      shell("t2", { botSession: true, completedAt: "2026-12-11T00:05:00Z" }),
    ]);
    await settle();
    expect(mocks.scheduleNotificationAsync).toHaveBeenCalledTimes(1);
    expect(mocks.scheduleNotificationAsync).toHaveBeenCalledWith(
      expect.objectContaining({
        content: expect.objectContaining({
          data: expect.objectContaining({ kind: "bot_reply", threadId: "t2", botId: "main" }),
        }),
        trigger: { channelId: "bot_replies" },
      }),
    );
  });

  it("follows the computer's finished-turn setting and bot alert mode", async () => {
    mocks.hostSettings.value = {
      notifications: {
        turnCompleteMode: "off",
        phoneOnlyWhenAway: true,
        awayAfterSecs: 60,
        heldEscalationSecs: 30,
        muteExemptNeedsYou: true,
      },
      goatBotAlerts: "needs_you",
    };
    start();
    await settle();
    registry.set(atoms.shells, [
      shell("t1", { completedAt: "2026-12-11T00:06:00Z" }),
      shell("t2", { botSession: true, completedAt: "2026-12-11T00:05:00Z" }),
    ]);
    await settle();
    expect(mocks.scheduleNotificationAsync).not.toHaveBeenCalled();
  });

  it("stays quiet without OS permission and when bot alerts on this device are off", async () => {
    mocks.permission = { granted: false, status: "denied", canAskAgain: false };
    start();
    await settle();
    registry.set(atoms.shells, [shell("t1", { pendingRequestId: "req-1" }), shell("t2", { botSession: true })]);
    await settle();
    expect(mocks.scheduleNotificationAsync).not.toHaveBeenCalled();

    mocks.permission = { granted: true, status: "granted", canAskAgain: true };
    registry.set(atoms.preferences, AsyncResult.success({ goatBotLocalAlerts: false }));
    registry.set(atoms.shells, [shell("t1", { pendingRequestId: "req-2" }), shell("t2", { botSession: true })]);
    await settle();
    expect(mocks.scheduleNotificationAsync).not.toHaveBeenCalled();
  });

  it("leaves computers that serve the older bot attention feed to that feed", async () => {
    registry.set(atoms.capabilities, { goatBotAttention: true });
    start();
    await settle();
    registry.set(atoms.shells, [shell("t1", { pendingRequestId: "req-1" }), shell("t2", { botSession: true })]);
    await settle();
    expect(mocks.scheduleNotificationAsync).not.toHaveBeenCalled();
  });
});

describe("local alerts next to the computer's own pushes and holds", () => {
  const settings = (patch: object) => ({
    notifications: {
      turnCompleteMode: "unfocused",
      phoneOnlyWhenAway: false,
      awayAfterSecs: 60,
      heldEscalationSecs: 0,
      muteExemptNeedsYou: true,
      ...patch,
    },
    goatBotAlerts: "needs_you_and_results",
  });

  beforeEach(() => {
    mocks.permission = { granted: true, status: "granted", canAskAgain: true };
    mocks.store.set("goat.notifications.permission-prompted", "1");
    registry.set(atoms.preferences, AsyncResult.success({}));
    registry.set(atoms.capabilities, {});
    registry.set(atoms.shells, [shell("t1"), shell("t2")]);
    registry.set(atoms.connected, [ENV]);
  });

  it("stays out of the way when the computer pushes to this phone, so one event never alerts twice", async () => {
    mocks.pushes.value = true;
    start();
    await settle();
    registry.set(atoms.shells, [shell("t1", { pendingRequestId: "req-1" }), shell("t2", { completedAt: "2026-12-11T00:05:00Z" })]);
    await settle();
    expect(mocks.scheduleNotificationAsync).not.toHaveBeenCalled();
  });

  it("in the background, holds an ask for the desktop grace and drops it when it was answered meanwhile", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    mocks.appState.currentState = "background";
    mocks.hostSettings.value = settings({ heldEscalationSecs: 30 });
    start();
    await settle();
    registry.set(atoms.shells, [shell("t1", { pendingRequestId: "req-1" }), shell("t2", { pendingRequestId: "req-2" })]);
    await settle();
    expect(mocks.scheduleNotificationAsync).not.toHaveBeenCalled();
    // t2's ask is answered on the computer during the grace; t1's is still open.
    registry.set(atoms.shells, [shell("t1", { pendingRequestId: "req-1" }), shell("t2")]);
    await settle();
    vi.advanceTimersByTime(30_000);
    await settle();
    expect(mocks.scheduleNotificationAsync).toHaveBeenCalledTimes(1);
    expect(mocks.scheduleNotificationAsync).toHaveBeenCalledWith(
      expect.objectContaining({ content: expect.objectContaining({ data: expect.objectContaining({ threadId: "t1" }) }) }),
    );
  });

  it("in the background, holds a finished turn while the person may be at the desktop and posts it only if still unseen", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    mocks.appState.currentState = "background";
    mocks.hostSettings.value = settings({ phoneOnlyWhenAway: true, awayAfterSecs: 60 });
    start();
    await settle();
    registry.set(atoms.shells, [
      shell("t1", { completedAt: "2026-12-11T00:05:00Z", unread: true }),
      shell("t2", { completedAt: "2026-12-11T00:05:00Z", unread: true }),
    ]);
    await settle();
    expect(mocks.scheduleNotificationAsync).not.toHaveBeenCalled();
    // The person reads t2 on the desktop during the wait: they are there, so the phone stays quiet for it.
    registry.set(atoms.shells, [
      shell("t1", { completedAt: "2026-12-11T00:05:00Z", unread: true }),
      shell("t2", { completedAt: "2026-12-11T00:05:00Z" }),
    ]);
    await settle();
    vi.advanceTimersByTime(60_000);
    await settle();
    expect(mocks.scheduleNotificationAsync).toHaveBeenCalledTimes(1);
    expect(mocks.scheduleNotificationAsync).toHaveBeenCalledWith(
      expect.objectContaining({ content: expect.objectContaining({ data: expect.objectContaining({ threadId: "t1" }) }) }),
    );
  });

  it("drops a held alert when the computer starts pushing to this phone or disconnects meanwhile", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    mocks.appState.currentState = "background";
    mocks.hostSettings.value = settings({ heldEscalationSecs: 30 });
    start();
    await settle();
    registry.set(atoms.shells, [shell("t1", { pendingRequestId: "req-1" }), shell("t2")]);
    await settle();
    mocks.pushes.value = true;
    vi.advanceTimersByTime(30_000);
    await settle();
    expect(mocks.scheduleNotificationAsync).not.toHaveBeenCalled();

    mocks.pushes.value = false;
    registry.set(atoms.shells, [shell("t1", { pendingRequestId: "req-1" }), shell("t2", { pendingRequestId: "req-2" })]);
    await settle();
    registry.set(atoms.shellState, { status: "connecting" });
    await settle();
    vi.advanceTimersByTime(30_000);
    await settle();
    expect(mocks.scheduleNotificationAsync).not.toHaveBeenCalled();
  });

  it("never reports a stopped turn or an archived thread as finished", async () => {
    start();
    await settle();
    registry.set(atoms.shells, [
      shell("t1", { status: "interrupted", completedAt: "2026-12-11T00:05:00Z" }),
      shell("t2", { archived: true, completedAt: "2026-12-11T00:05:00Z" }),
    ]);
    await settle();
    expect(mocks.scheduleNotificationAsync).not.toHaveBeenCalled();
  });
});
