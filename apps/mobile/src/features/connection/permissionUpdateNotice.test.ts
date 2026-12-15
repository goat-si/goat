import type { EnvironmentPresentation as BaseEnvironmentPresentation } from "@goat2/client-runtime/connection";
import {
  AuthStandardClientScopes,
  type AuthSessionState,
  type EnvironmentId,
} from "@goat2/contracts";
import * as Option from "effect/Option";
import { AsyncResult, Atom } from "effect/reactivity";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

type AlertButton = {
  readonly text?: string;
  readonly onPress?: () => void;
};

type AlertCall = {
  readonly title: string;
  readonly message?: string;
  readonly buttons?: ReadonlyArray<AlertButton>;
  readonly options?: { readonly cancelable?: boolean };
};

const STORAGE_KEY = "goat.permission-update.v1";
const EXPECTED_MESSAGE =
  "This connection still uses the old permissions, so some actions may no longer be available. Pair again using a new link with the permissions you need.";

const mocks = vi.hoisted(() => ({
  platform: "ios" as "ios" | "android",
  appState: "active" as string | null,
  listeners: new Set<(state: string) => void>(),
  addEventListener: vi.fn<(event: string, listener: (state: string) => void) => { remove: () => void }>(),
  isProtectedDataAvailable: vi.fn<() => Promise<boolean>>(),
  getItemAsync: vi.fn<(key: string) => Promise<string | null>>(),
  setItemAsync: vi.fn<(key: string, value: string) => Promise<void>>(),
  deleteItemAsync: vi.fn<(key: string) => Promise<void>>(),
  setItem: vi.fn<(key: string, value: string) => void>(),
  alertCalls: [] as AlertCall[],
  alert: vi.fn<
    (
      title: string,
      message?: string,
      buttons?: ReadonlyArray<AlertButton>,
      options?: { readonly cancelable?: boolean },
    ) => void
  >(),
}));

vi.mock("react-native", () => ({
  Platform: {
    get OS() {
      return mocks.platform;
    },
  },
  AppState: {
    get currentState() {
      return mocks.appState;
    },
    addEventListener: (event: string, listener: (state: string) => void) =>
      mocks.addEventListener(event, listener),
  },
  Alert: {
    alert: (
      title: string,
      message?: string,
      buttons?: ReadonlyArray<AlertButton>,
      options?: { readonly cancelable?: boolean },
    ) => mocks.alert(title, message, buttons, options),
  },
}));

vi.mock("expo", () => ({
  requireOptionalNativeModule: (name: string) =>
    name === "GoatNativeControls"
      ? { isProtectedDataAvailable: () => mocks.isProtectedDataAvailable() }
      : null,
}));

vi.mock("expo-secure-store", () => ({
  WHEN_UNLOCKED_THIS_DEVICE_ONLY: "WHEN_UNLOCKED_THIS_DEVICE_ONLY",
  getItemAsync: (key: string) => mocks.getItemAsync(key),
  setItemAsync: (key: string, value: string) => mocks.setItemAsync(key, value),
  deleteItemAsync: (key: string) => mocks.deleteItemAsync(key),
  setItem: (key: string, value: string) => mocks.setItem(key, value),
}));

vi.mock("../../connection/catalog", () => ({
  environmentCatalog: {},
}));

vi.mock("../../state/presentation", async () => {
  const { Atom } = await import("effect/reactivity");
  const presentationsAtom = Atom.make(
    new Map<EnvironmentId, BaseEnvironmentPresentation>(),
  ).pipe(Atom.keepAlive);
  return {
    environmentPresentations: {
      presentationsAtom,
    },
  };
});

vi.mock("../../state/session", async () => {
  const { AsyncResult, Atom } = await import("effect/reactivity");
  const sessionAtoms = new Map<
    EnvironmentId,
    Atom.Writable<AsyncResult.AsyncResult<AuthSessionState, unknown>>
  >();
  const sessionStateAtom = (environmentId: EnvironmentId) => {
    let atom = sessionAtoms.get(environmentId);
    if (!atom) {
      atom = Atom.make<AsyncResult.AsyncResult<AuthSessionState, unknown>>(
        AsyncResult.initial(),
      ).pipe(Atom.keepAlive);
      sessionAtoms.set(environmentId, atom);
    }
    return atom;
  };
  return {
    environmentSession: {
      sessionStateAtom,
    },
  };
});

function makePresentation(environmentId: string, label: string): BaseEnvironmentPresentation {
  return {
    entry: {
      target: {
        _tag: "Goat2PenConnectionTarget",
        environmentId: environmentId as EnvironmentId,
        label,
      },
      routes: [],
      profile: Option.none(),
    },
  } as unknown as BaseEnvironmentPresentation;
}

const LEGACY_SESSION = {
  authenticated: true,
  scopes: ["orchestration:read", "orchestration:operate"],
  permissions: ["orchestration:read", "orchestration:operate"],
} as unknown as AuthSessionState;

const MODERN_SESSION = {
  authenticated: true,
  scopes: ["orchestration:read", "orchestration:operate"],
  permissions: [...AuthStandardClientScopes],
} as unknown as AuthSessionState;

async function flushMicrotasks(turns = 10): Promise<void> {
  for (let index = 0; index < turns; index += 1) {
    await Promise.resolve();
  }
}

async function setupHarness() {
  const { environmentPresentations } = await import("../../state/presentation");
  const { environmentSession } = await import("../../state/session");
  const { appAtomRegistry } = await import("../../state/atom-registry");
  const { installPermissionUpdateNotice } = await import("./permissionUpdateNotice");

  const presentationsAtom = environmentPresentations.presentationsAtom as unknown as Atom.Writable<
    ReadonlyMap<EnvironmentId, BaseEnvironmentPresentation>
  >;
  const sessionStateAtom = environmentSession.sessionStateAtom as unknown as (
    environmentId: EnvironmentId,
  ) => Atom.Writable<AsyncResult.AsyncResult<AuthSessionState, unknown>>;

  const setEnvironment = (
    id: string,
    label: string,
    session: AsyncResult.AsyncResult<AuthSessionState, unknown>,
  ) => {
    const envId = id as EnvironmentId;
    appAtomRegistry.set(sessionStateAtom(envId), session);
    const next = new Map(appAtomRegistry.get(presentationsAtom));
    next.set(envId, makePresentation(id, label));
    appAtomRegistry.set(presentationsAtom, next);
  };

  const removeEnvironment = (id: string) => {
    const envId = id as EnvironmentId;
    const next = new Map(appAtomRegistry.get(presentationsAtom));
    next.delete(envId);
    appAtomRegistry.set(presentationsAtom, next);
  };

  const setSession = (
    id: string,
    session: AsyncResult.AsyncResult<AuthSessionState, unknown>,
  ) => {
    appAtomRegistry.set(sessionStateAtom(id as EnvironmentId), session);
  };

  const emitAppState = (state: string) => {
    mocks.appState = state;
    for (const listener of [...mocks.listeners]) {
      listener(state);
    }
  };

  return {
    installPermissionUpdateNotice,
    appAtomRegistry,
    setEnvironment,
    removeEnvironment,
    setSession,
    emitAppState,
  };
}

let activeDisposers: Array<() => void> = [];
let activeRegistries: Array<{ dispose: () => void }> = [];
let unhandledRejections: Array<unknown> = [];
const onUnhandledRejection = (reason: unknown) => {
  unhandledRejections.push(reason);
};

beforeEach(() => {
  vi.resetModules();
  activeDisposers = [];
  activeRegistries = [];
  unhandledRejections = [];
  process.on("unhandledRejection", onUnhandledRejection);

  mocks.platform = "ios";
  mocks.appState = "active";
  mocks.listeners.clear();
  mocks.alertCalls = [];

  mocks.addEventListener.mockReset().mockImplementation((_event, listener) => {
    mocks.listeners.add(listener);
    return { remove: () => mocks.listeners.delete(listener) };
  });
  mocks.isProtectedDataAvailable.mockReset().mockResolvedValue(true);
  mocks.getItemAsync.mockReset().mockResolvedValue(null);
  mocks.setItemAsync.mockReset().mockResolvedValue(undefined);
  mocks.deleteItemAsync.mockReset().mockResolvedValue(undefined);
  mocks.setItem.mockReset();
  mocks.alert.mockReset().mockImplementation((title, message, buttons, options) => {
    mocks.alertCalls.push({ title, message, buttons, options });
  });
});

afterEach(async () => {
  for (const dispose of activeDisposers.splice(0)) dispose();
  for (const registry of activeRegistries.splice(0)) registry.dispose();
  await flushMicrotasks();
  process.off("unhandledRejection", onUnhandledRejection);
  expect(unhandledRejections).toEqual([]);
});

describe("installPermissionUpdateNotice", () => {
  it("waits for the next activation when iOS locks after startup protection cleared", async () => {
    const harness = await setupHarness();
    activeRegistries.push(harness.appAtomRegistry);
    await (await import("../../lib/protectedData")).whenProtectedDataAvailable();
    harness.emitAppState("background");
    mocks.getItemAsync.mockResolvedValueOnce(JSON.stringify(["env-a"]));
    activeDisposers.push(harness.installPermissionUpdateNotice());
    harness.setEnvironment("env-a", "MacBook", AsyncResult.success(LEGACY_SESSION));
    await flushMicrotasks();
    expect(mocks.getItemAsync).not.toHaveBeenCalled();
    harness.emitAppState("active");
    await flushMicrotasks();
    expect(mocks.getItemAsync).toHaveBeenCalledOnce();
    expect(mocks.alertCalls).toHaveLength(0);
    expect(mocks.listeners.size).toBe(0);
  });

  it.each(["active", "background"] as const)(
    "defers protected-data wait and dismissal storage read when no legacy permission target exists (%s launch)",
    async (appState) => {
      mocks.appState = appState;
      mocks.isProtectedDataAvailable.mockResolvedValue(false);

      const harness = await setupHarness();
      activeRegistries.push(harness.appAtomRegistry);
      activeDisposers.push(harness.installPermissionUpdateNotice());

      await flushMicrotasks();
      expect(mocks.isProtectedDataAvailable).not.toHaveBeenCalled();
      expect(mocks.addEventListener).not.toHaveBeenCalled();
      expect(mocks.getItemAsync).not.toHaveBeenCalled();
      expect(mocks.alertCalls).toHaveLength(0);

      // Non-legacy, waiting legacy, initial, and failed sessions remain ineligible.
      harness.setEnvironment("env-modern", "Modern Mac", AsyncResult.success(MODERN_SESSION));
      harness.setEnvironment(
        "env-waiting",
        "Waiting Mac",
        AsyncResult.success(LEGACY_SESSION, { waiting: true }),
      );
      harness.setEnvironment("env-initial", "Initial Mac", AsyncResult.initial());
      harness.setEnvironment("env-failed", "Failed Mac", AsyncResult.fail(new Error("offline")));

      await flushMicrotasks();
      expect(mocks.isProtectedDataAvailable).not.toHaveBeenCalled();
      expect(mocks.addEventListener).not.toHaveBeenCalled();
      expect(mocks.getItemAsync).not.toHaveBeenCalled();
      expect(mocks.alertCalls).toHaveLength(0);
    },
  );

  it("loads dismissals once on initial eligibility, keeps at most one pending read, and presents notices one at a time", async () => {
    const pendingRead = Promise.withResolvers<string | null>();
    mocks.getItemAsync.mockImplementationOnce(() => pendingRead.promise);

    const harness = await setupHarness();
    activeRegistries.push(harness.appAtomRegistry);
    harness.setEnvironment("env-already", "Already Dismissed", AsyncResult.success(LEGACY_SESSION));
    harness.setEnvironment("env-a", "Mac Studio", AsyncResult.success(LEGACY_SESSION));
    harness.setEnvironment("env-b", "Linux Box", AsyncResult.success(LEGACY_SESSION));

    activeDisposers.push(harness.installPermissionUpdateNotice());
    await flushMicrotasks();

    expect(mocks.getItemAsync).toHaveBeenCalledTimes(1);
    expect(mocks.getItemAsync).toHaveBeenCalledWith(STORAGE_KEY);
    expect(mocks.alertCalls).toHaveLength(0);

    // Additional legacy updates while the first read is still pending must not start a second read.
    harness.setEnvironment("env-c", "Work Mini", AsyncResult.success(LEGACY_SESSION));
    harness.setEnvironment("env-a", "Mac Studio Pro", AsyncResult.success(LEGACY_SESSION));
    await flushMicrotasks();

    expect(mocks.getItemAsync).toHaveBeenCalledTimes(1);
    expect(mocks.alertCalls).toHaveLength(0);

    pendingRead.resolve(JSON.stringify(["env-already"]));
    await flushMicrotasks();

    expect(mocks.alertCalls).toHaveLength(1);
    expect(mocks.alertCalls[0]).toMatchObject({
      title: "Permissions have changed for Mac Studio Pro",
      message: EXPECTED_MESSAGE,
      options: { cancelable: false },
    });
    expect(mocks.alertCalls[0]?.buttons).toHaveLength(1);
    expect(mocks.alertCalls[0]?.buttons?.[0]?.text).toBe("Got it");

    // Updates while an alert is open must not open a concurrent alert or trigger another read.
    harness.setEnvironment("env-d", "Extra Host", AsyncResult.success(LEGACY_SESSION));
    await flushMicrotasks();
    expect(mocks.alertCalls).toHaveLength(1);
    expect(mocks.getItemAsync).toHaveBeenCalledTimes(1);

    // Dismissing one alert persists the accumulated set and advances to the next eligible target.
    mocks.alertCalls[0]?.buttons?.[0]?.onPress?.();
    await flushMicrotasks();

    expect(mocks.setItemAsync).toHaveBeenCalledTimes(1);
    expect(mocks.setItemAsync).toHaveBeenLastCalledWith(
      STORAGE_KEY,
      JSON.stringify(["env-already", "env-a"]),
    );
    expect(mocks.alertCalls).toHaveLength(2);
    expect(mocks.alertCalls[1]?.title).toBe("Permissions have changed for Linux Box");

    mocks.alertCalls[1]?.buttons?.[0]?.onPress?.();
    await flushMicrotasks();
    expect(mocks.setItemAsync).toHaveBeenLastCalledWith(
      STORAGE_KEY,
      JSON.stringify(["env-already", "env-a", "env-b"]),
    );
    expect(mocks.alertCalls).toHaveLength(3);
    expect(mocks.alertCalls[2]?.title).toBe("Permissions have changed for Work Mini");

    mocks.alertCalls[2]?.buttons?.[0]?.onPress?.();
    await flushMicrotasks();
    expect(mocks.alertCalls).toHaveLength(4);
    expect(mocks.alertCalls[3]?.title).toBe("Permissions have changed for Extra Host");

    mocks.alertCalls[3]?.buttons?.[0]?.onPress?.();
    await flushMicrotasks();
    expect(mocks.alertCalls).toHaveLength(4);
    expect(mocks.getItemAsync).toHaveBeenCalledTimes(1);
  });

  it("defers the read until later eligibility and respects delayed iOS protected-data unlock", async () => {
    mocks.platform = "ios";
    mocks.appState = "background";
    mocks.isProtectedDataAvailable.mockResolvedValue(false);

    const harness = await setupHarness();
    activeRegistries.push(harness.appAtomRegistry);
    activeDisposers.push(harness.installPermissionUpdateNotice());
    await flushMicrotasks();

    expect(mocks.isProtectedDataAvailable).not.toHaveBeenCalled();
    expect(mocks.getItemAsync).not.toHaveBeenCalled();

    // First legacy target triggers protected-data wait, not a locked keychain read.
    harness.setEnvironment("env-a", "MacBook", AsyncResult.success(LEGACY_SESSION));
    await flushMicrotasks();

    expect(mocks.isProtectedDataAvailable).toHaveBeenCalledTimes(1);
    expect(mocks.addEventListener).toHaveBeenCalledTimes(1);
    expect(mocks.getItemAsync).not.toHaveBeenCalled();
    expect(mocks.alertCalls).toHaveLength(0);

    // Non-active transitions and additional targets keep a single pending read.
    harness.emitAppState("inactive");
    harness.setEnvironment("env-b", "Studio", AsyncResult.success(LEGACY_SESSION));
    await flushMicrotasks();

    expect(mocks.isProtectedDataAvailable).toHaveBeenCalledTimes(1);
    expect(mocks.addEventListener).toHaveBeenCalledTimes(1);
    expect(mocks.getItemAsync).not.toHaveBeenCalled();
    expect(mocks.alertCalls).toHaveLength(0);

    // Unlocking reads storage once and presents notices one at a time.
    harness.emitAppState("active");
    await flushMicrotasks();

    expect(mocks.getItemAsync).toHaveBeenCalledTimes(1);
    expect(mocks.alertCalls).toHaveLength(1);
    expect(mocks.alertCalls[0]?.title).toBe("Permissions have changed for MacBook");

    mocks.alertCalls[0]?.buttons?.[0]?.onPress?.();
    await flushMicrotasks();
    expect(mocks.alertCalls).toHaveLength(2);
    expect(mocks.alertCalls[1]?.title).toBe("Permissions have changed for Studio");
  });

  it("skips storage read and prompt when the target disappears before unlock, then reads when a later target becomes eligible", async () => {
    mocks.platform = "ios";
    mocks.appState = "background";
    mocks.isProtectedDataAvailable.mockResolvedValue(false);

    const harness = await setupHarness();
    activeRegistries.push(harness.appAtomRegistry);
    activeDisposers.push(harness.installPermissionUpdateNotice());

    harness.setEnvironment("env-a", "Temporary Host", AsyncResult.success(LEGACY_SESSION));
    await flushMicrotasks();
    expect(mocks.addEventListener).toHaveBeenCalledTimes(1);
    expect(mocks.getItemAsync).not.toHaveBeenCalled();

    // Remove eligibility before protected data unlocks.
    harness.removeEnvironment("env-a");
    await flushMicrotasks();

    harness.emitAppState("active");
    await flushMicrotasks();

    expect(mocks.getItemAsync).not.toHaveBeenCalled();
    expect(mocks.alertCalls).toHaveLength(0);

    // A later legacy target reads storage once and prompts.
    harness.setEnvironment("env-b", "Later Host", AsyncResult.success(LEGACY_SESSION));
    await flushMicrotasks();

    expect(mocks.getItemAsync).toHaveBeenCalledTimes(1);
    expect(mocks.alertCalls).toHaveLength(1);
    expect(mocks.alertCalls[0]?.title).toBe("Permissions have changed for Later Host");
  });

  it("rechecks latest targets after an in-flight read when subjects are removed or replaced", async () => {
    const firstRead = Promise.withResolvers<string | null>();
    mocks.getItemAsync.mockImplementationOnce(() => firstRead.promise);

    const harness = await setupHarness();
    activeRegistries.push(harness.appAtomRegistry);
    harness.setEnvironment("env-a", "Removed Host", AsyncResult.success(LEGACY_SESSION));
    activeDisposers.push(harness.installPermissionUpdateNotice());
    await flushMicrotasks();

    expect(mocks.getItemAsync).toHaveBeenCalledTimes(1);

    // Upgrade env-a to modern permissions while the read is in flight.
    harness.setSession("env-a", AsyncResult.success(MODERN_SESSION));
    firstRead.resolve(null);
    await flushMicrotasks();

    expect(mocks.alertCalls).toHaveLength(0);

    // Once dismissals are loaded, a newly eligible target prompts immediately without another read.
    harness.setEnvironment("env-b", "Replacement Host", AsyncResult.success(LEGACY_SESSION));
    await flushMicrotasks();

    expect(mocks.getItemAsync).toHaveBeenCalledTimes(1);
    expect(mocks.alertCalls).toHaveLength(1);
    expect(mocks.alertCalls[0]?.title).toBe("Permissions have changed for Replacement Host");
  });

  it("prompts the replacement target when the initial subject is swapped during an in-flight read", async () => {
    const pendingRead = Promise.withResolvers<string | null>();
    mocks.getItemAsync.mockImplementationOnce(() => pendingRead.promise);

    const harness = await setupHarness();
    activeRegistries.push(harness.appAtomRegistry);
    harness.setEnvironment("env-a", "Old Host", AsyncResult.success(LEGACY_SESSION));
    activeDisposers.push(harness.installPermissionUpdateNotice());
    await flushMicrotasks();

    harness.removeEnvironment("env-a");
    harness.setEnvironment("env-b", "Fresh Host", AsyncResult.success(LEGACY_SESSION));
    pendingRead.resolve(JSON.stringify(["env-a"]));
    await flushMicrotasks();

    expect(mocks.alertCalls).toHaveLength(1);
    expect(mocks.alertCalls[0]?.title).toBe("Permissions have changed for Fresh Host");
  });

  it("handles read rejection, malformed storage, and write rejection without unhandled rejections", async () => {
    mocks.getItemAsync.mockRejectedValueOnce(new Error("Keychain read failed"));
    mocks.setItemAsync.mockRejectedValue(new Error("Keychain write failed"));

    const harness = await setupHarness();
    activeRegistries.push(harness.appAtomRegistry);
    harness.setEnvironment("env-a", "Host A", AsyncResult.success(LEGACY_SESSION));
    harness.setEnvironment("env-b", "Host B", AsyncResult.success(LEGACY_SESSION));

    activeDisposers.push(harness.installPermissionUpdateNotice());
    await flushMicrotasks();

    expect(mocks.getItemAsync).toHaveBeenCalledTimes(1);
    expect(mocks.alertCalls).toHaveLength(1);
    expect(mocks.alertCalls[0]?.title).toBe("Permissions have changed for Host A");

    // Dismissing with a rejecting write still advances and remembers dismissal for this launch.
    mocks.alertCalls[0]?.buttons?.[0]?.onPress?.();
    await flushMicrotasks();

    expect(mocks.setItemAsync).toHaveBeenCalledTimes(1);
    expect(mocks.alertCalls).toHaveLength(2);
    expect(mocks.alertCalls[1]?.title).toBe("Permissions have changed for Host B");

    mocks.alertCalls[1]?.buttons?.[0]?.onPress?.();
    await flushMicrotasks();

    // Updating atoms again does not re-prompt dismissed environments or re-read storage.
    harness.setEnvironment("env-a", "Host A Renamed", AsyncResult.success(LEGACY_SESSION));
    await flushMicrotasks();

    expect(mocks.alertCalls).toHaveLength(2);
    expect(mocks.getItemAsync).toHaveBeenCalledTimes(1);
    expect(unhandledRejections).toEqual([]);
  });

  it("handles malformed JSON in storage without unhandled rejections", async () => {
    mocks.getItemAsync.mockResolvedValueOnce("{corrupt-json");

    const harness = await setupHarness();
    activeRegistries.push(harness.appAtomRegistry);
    harness.setEnvironment("env-a", "Host A", AsyncResult.success(LEGACY_SESSION));

    activeDisposers.push(harness.installPermissionUpdateNotice());
    await flushMicrotasks();

    expect(mocks.alertCalls).toHaveLength(1);
    expect(mocks.alertCalls[0]?.title).toBe("Permissions have changed for Host A");
    expect(unhandledRejections).toEqual([]);
  });

  it("stops reads and prompts after dispose before eligibility", async () => {
    const harness = await setupHarness();
    activeRegistries.push(harness.appAtomRegistry);
    const dispose = harness.installPermissionUpdateNotice();
    dispose();

    harness.setEnvironment("env-a", "Late Host", AsyncResult.success(LEGACY_SESSION));
    await flushMicrotasks();

    expect(mocks.isProtectedDataAvailable).not.toHaveBeenCalled();
    expect(mocks.getItemAsync).not.toHaveBeenCalled();
    expect(mocks.alertCalls).toHaveLength(0);
  });

  it("skips storage read and prompt when disposed while awaiting protected-data unlock", async () => {
    mocks.platform = "ios";
    mocks.appState = "background";
    mocks.isProtectedDataAvailable.mockResolvedValue(false);

    const harness = await setupHarness();
    activeRegistries.push(harness.appAtomRegistry);
    harness.setEnvironment("env-a", "Locked Host", AsyncResult.success(LEGACY_SESSION));

    const dispose = harness.installPermissionUpdateNotice();
    await flushMicrotasks();
    expect(mocks.addEventListener).toHaveBeenCalledTimes(1);
    expect(mocks.getItemAsync).not.toHaveBeenCalled();

    dispose();
    harness.emitAppState("active");
    await flushMicrotasks();

    expect(mocks.getItemAsync).not.toHaveBeenCalled();
    expect(mocks.alertCalls).toHaveLength(0);
  });

  it("preserves protected-data lock when native availability check rejects until activation", async () => {
    mocks.platform = "ios";
    mocks.appState = "background";
    mocks.isProtectedDataAvailable.mockRejectedValueOnce(
      new Error("Protected data check unavailable."),
    );

    const harness = await setupHarness();
    activeRegistries.push(harness.appAtomRegistry);
    harness.setEnvironment("env-a", "Locked Check Host", AsyncResult.success(LEGACY_SESSION));
    activeDisposers.push(harness.installPermissionUpdateNotice());
    await flushMicrotasks();

    expect(mocks.isProtectedDataAvailable).toHaveBeenCalledTimes(1);
    expect(mocks.getItemAsync).not.toHaveBeenCalled();
    expect(mocks.alertCalls).toHaveLength(0);

    harness.emitAppState("active");
    await flushMicrotasks();

    expect(mocks.getItemAsync).toHaveBeenCalledTimes(1);
    expect(mocks.alertCalls).toHaveLength(1);
    expect(mocks.alertCalls[0]?.title).toBe("Permissions have changed for Locked Check Host");
    expect(unhandledRejections).toEqual([]);
  });

  it("handles read rejection after target removal or disposal without prompting or unhandled rejections", async () => {
    const removedRead = Promise.withResolvers<string | null>();
    mocks.getItemAsync.mockImplementationOnce(() => removedRead.promise);

    const harness = await setupHarness();
    activeRegistries.push(harness.appAtomRegistry);
    harness.setEnvironment("env-a", "Disappearing Host", AsyncResult.success(LEGACY_SESSION));
    const dispose = harness.installPermissionUpdateNotice();
    await flushMicrotasks();

    expect(mocks.getItemAsync).toHaveBeenCalledTimes(1);
    harness.removeEnvironment("env-a");
    removedRead.reject(new Error("Keychain read failed"));
    await flushMicrotasks();

    expect(mocks.alertCalls).toHaveLength(0);
    expect(unhandledRejections).toEqual([]);
    dispose();
  });

  it("does not prompt when disposed while a dismissal read is in flight", async () => {
    const pendingRead = Promise.withResolvers<string | null>();
    mocks.getItemAsync.mockImplementationOnce(() => pendingRead.promise);

    const harness = await setupHarness();
    activeRegistries.push(harness.appAtomRegistry);
    harness.setEnvironment("env-a", "In-Flight Host", AsyncResult.success(LEGACY_SESSION));

    const dispose = harness.installPermissionUpdateNotice();
    await flushMicrotasks();
    expect(mocks.getItemAsync).toHaveBeenCalledTimes(1);

    dispose();
    pendingRead.resolve(null);
    await flushMicrotasks();

    expect(mocks.alertCalls).toHaveLength(0);
  });

  it("does not prompt or emit unhandled rejections when disposed while a rejecting read is in flight", async () => {
    const pendingRead = Promise.withResolvers<string | null>();
    mocks.getItemAsync.mockImplementationOnce(() => pendingRead.promise);

    const harness = await setupHarness();
    activeRegistries.push(harness.appAtomRegistry);
    harness.setEnvironment("env-a", "In-Flight Reject Host", AsyncResult.success(LEGACY_SESSION));

    const dispose = harness.installPermissionUpdateNotice();
    await flushMicrotasks();
    expect(mocks.getItemAsync).toHaveBeenCalledTimes(1);

    dispose();
    pendingRead.reject(new Error("Keychain read failed"));
    await flushMicrotasks();

    expect(mocks.alertCalls).toHaveLength(0);
    expect(unhandledRejections).toEqual([]);
  });

  it("does not present the next notice if disposed while an alert is open", async () => {
    const harness = await setupHarness();
    activeRegistries.push(harness.appAtomRegistry);
    harness.setEnvironment("env-a", "First Host", AsyncResult.success(LEGACY_SESSION));
    harness.setEnvironment("env-b", "Second Host", AsyncResult.success(LEGACY_SESSION));

    const dispose = harness.installPermissionUpdateNotice();
    await flushMicrotasks();

    expect(mocks.alertCalls).toHaveLength(1);
    expect(mocks.alertCalls[0]?.title).toBe("Permissions have changed for First Host");

    dispose();
    mocks.alertCalls[0]?.buttons?.[0]?.onPress?.();
    await flushMicrotasks();

    expect(mocks.setItemAsync).toHaveBeenCalledWith(STORAGE_KEY, JSON.stringify(["env-a"]));
    expect(mocks.alertCalls).toHaveLength(1);
  });
});
