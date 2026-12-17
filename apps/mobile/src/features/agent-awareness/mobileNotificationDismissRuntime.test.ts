import { EnvironmentRegistry, EnvironmentSupervisor } from "@goat2/client-runtime/connection";
import { EnvironmentId, type DecisionFeed } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { Atom, AtomRegistry } from "effect/reactivity";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const envA = EnvironmentId.make("env-a");

const catalogAtom = Atom.make<{
  readonly isReady: boolean;
  readonly entries: ReadonlyMap<EnvironmentId, { readonly environmentId: EnvironmentId }>;
}>({
  isReady: true,
  entries: new Map([[envA, { environmentId: envA }]]),
});
const connectedIdsAtom = Atom.make<ReadonlyArray<EnvironmentId>>([envA]);
const feedAtom = Atom.make<DecisionFeed | null>(null);
const shellStatusAtom = Atom.make<"synchronizing" | "live">("synchronizing");
const summaryAtom = Atom.make<{ readonly count: number }>({ count: 1 });
const quietShellsAtom = Atom.make<ReadonlyArray<unknown>>([]);

const mockNotifications = vi.hoisted(() => {
  let receivedListener: ((notification: unknown) => void) | null = null;
  const getPresentedNotificationsAsync = vi.fn<() => Promise<ReadonlyArray<unknown>>>(async () => []);
  const dismissNotificationAsync = vi.fn<(id: string) => Promise<void>>(async () => {});
  const setBadgeCountAsync = vi.fn<(count: number) => Promise<boolean>>(async () => true);
  const addNotificationReceivedListener = vi.fn((cb: (notification: unknown) => void) => {
    receivedListener = cb;
    return {
      remove: vi.fn(() => {
        if (receivedListener === cb) receivedListener = null;
      }),
    };
  });
  return {
    getPresentedNotificationsAsync,
    dismissNotificationAsync,
    setBadgeCountAsync,
    addNotificationReceivedListener,
    emitReceived: (notification: unknown) => receivedListener?.(notification),
  };
});

vi.mock("expo-notifications", () => ({
  getPresentedNotificationsAsync: mockNotifications.getPresentedNotificationsAsync,
  dismissNotificationAsync: mockNotifications.dismissNotificationAsync,
  setBadgeCountAsync: mockNotifications.setBadgeCountAsync,
  addNotificationReceivedListener: mockNotifications.addNotificationReceivedListener,
}));

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  AppState: {
    currentState: "active",
    addEventListener: vi.fn(() => ({ remove: vi.fn() })),
  },
}));

vi.mock("../../connection/catalog", () => ({
  environmentCatalog: {
    get catalogValueAtom() {
      return catalogAtom;
    },
  },
}));

const mockConnectionRuntime = Atom.runtime(
  Layer.effect(
    EnvironmentRegistry.EnvironmentRegistry,
    Effect.gen(function* () {
      const sessionRef = yield* SubscriptionRef.make(Option.some({ client: {} }));
      const supervisor = {
        session: sessionRef,
      } as unknown as Effect.Success<typeof EnvironmentSupervisor.EnvironmentSupervisor>;
      return {
        followStream: <A, E, R>(_id: EnvironmentId, stream: Stream.Stream<A, E, R>) =>
          Stream.provideService(stream, EnvironmentSupervisor.EnvironmentSupervisor, supervisor),
      } as unknown as Effect.Success<typeof EnvironmentRegistry.EnvironmentRegistry>;
    }),
  ),
);

vi.mock("../../connection/runtime", () => ({
  connectionAtomRuntime: {
    atom: (...args: Parameters<typeof mockConnectionRuntime.atom>) =>
      mockConnectionRuntime.atom(...args),
    fn: (...args: Parameters<typeof mockConnectionRuntime.fn>) =>
      mockConnectionRuntime.fn(...args),
  },
}));

vi.mock("../../state/presentation", () => ({
  get connectedEnvironmentIdsAtom() {
    return connectedIdsAtom;
  },
}));

vi.mock("../../state/server", () => ({
  serverEnvironment: {
    decisionFeed: () => feedAtom,
  },
}));

vi.mock("../../state/shell", () => ({
  environmentShell: {
    statusAtom: () => shellStatusAtom,
  },
}));

vi.mock("../../state/threads", () => ({
  decisionInbox: {
    get summaryAtom() {
      return summaryAtom;
    },
  },
  environmentThreadShells: {
    get quietThreadShellsAtom() {
      return quietShellsAtom;
    },
  },
}));

import { startMobileNotificationDismissSync } from "./mobileNotificationDismissRuntime";

function makeAskFeed(requestId: string): DecisionFeed {
  return {
    items: [
      {
        id: requestId,
        status: "open",
        from: { threadId: "thr-1" },
        pending: { threadId: "thr-1", requestId },
      },
    ],
  } as unknown as DecisionFeed;
}

describe("startMobileNotificationDismissSync", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    mockNotifications.getPresentedNotificationsAsync.mockReset();
    mockNotifications.dismissNotificationAsync.mockReset();
    mockNotifications.setBadgeCountAsync.mockReset();
    mockNotifications.setBadgeCountAsync.mockResolvedValue(true);
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("invalidates an in-flight native scan synchronously when request A is replaced by request B with the same count", async () => {
    const registry = AtomRegistry.make();
    registry.set(catalogAtom, {
      isReady: true,
      entries: new Map([[envA, { environmentId: envA }]]),
    });
    registry.set(connectedIdsAtom, [envA]);
    registry.set(feedAtom, makeAskFeed("req-A"));
    registry.set(shellStatusAtom, "live");
    registry.set(summaryAtom, { count: 1 });
    registry.set(quietShellsAtom, []);

    const presentedForB = [
      {
        request: {
          identifier: "notif-B",
          content: {
            data: {
              environmentId: envA,
              threadId: "thr-1",
              requestId: "req-B",
              kind: "approval",
            },
          },
        },
      },
    ];

    let releaseFirstScan: ((items: ReadonlyArray<unknown>) => void) | null = null;
    mockNotifications.getPresentedNotificationsAsync
      .mockImplementationOnce(
        () =>
          new Promise<ReadonlyArray<unknown>>((resolve) => {
            releaseFirstScan = resolve;
          }),
      )
      .mockResolvedValue(presentedForB);

    const stop = startMobileNotificationDismissSync(registry, () => ({
      threadOnScreen: null,
      onInboxScreen: false,
    }));

    try {
      // Trigger the initial coalesced authoritative sync (snapshot has req-A).
      await vi.advanceTimersByTimeAsync(250);
      expect(mockNotifications.getPresentedNotificationsAsync).toHaveBeenCalledTimes(1);
      expect(releaseFirstScan).not.toBeNull();

      // While scan #1 is still awaiting native IPC, request A is replaced by request B
      // on the same thread (summary count stays 1). Invalidation MUST happen synchronously.
      registry.set(feedAtom, makeAskFeed("req-B"));

      // Scan #1 now resolves carrying notif-B; because it was invalidated synchronously,
      // it MUST NOT dismiss still-open notif-B.
      if (releaseFirstScan !== null) {
        (releaseFirstScan as (items: ReadonlyArray<unknown>) => void)(presentedForB);
      }
      await Promise.resolve();
      await Promise.resolve();
      expect(mockNotifications.dismissNotificationAsync).not.toHaveBeenCalled();

      // Coalesced follow-up scan runs against the fresh req-B snapshot and keeps notif-B open.
      await vi.advanceTimersByTimeAsync(250);
      expect(mockNotifications.getPresentedNotificationsAsync).toHaveBeenCalledTimes(2);
      expect(mockNotifications.dismissNotificationAsync).not.toHaveBeenCalled();
    } finally {
      stop();
    }
  });

  it("triggers authoritative sync when a connected feed goes null -> loaded or shell goes synchronizing -> live without summary changes", async () => {
    const registry = AtomRegistry.make();
    registry.set(catalogAtom, {
      isReady: true,
      entries: new Map([[envA, { environmentId: envA }]]),
    });
    registry.set(connectedIdsAtom, [envA]);
    registry.set(feedAtom, null);
    registry.set(shellStatusAtom, "synchronizing");
    registry.set(summaryAtom, { count: 0 });
    registry.set(quietShellsAtom, []);

    mockNotifications.getPresentedNotificationsAsync.mockResolvedValue([
      {
        request: {
          identifier: "stale-ask-1",
          content: {
            data: {
              environmentId: envA,
              threadId: "thr-1",
              requestId: "req-old",
              kind: "approval",
            },
          },
        },
      },
    ]);

    const stop = startMobileNotificationDismissSync(registry, () => ({
      threadOnScreen: null,
      onInboxScreen: false,
    }));

    try {
      // Initial sync fails closed while feed is null -> stale-ask-1 is NOT dismissed yet.
      await vi.advanceTimersByTimeAsync(250);
      expect(mockNotifications.getPresentedNotificationsAsync).toHaveBeenCalledTimes(1);
      expect(mockNotifications.dismissNotificationAsync).not.toHaveBeenCalled();

      // Feed finishes loading as empty without changing summaryAtom (count stays 0).
      registry.set(feedAtom, { items: [] } as unknown as DecisionFeed);
      await vi.advanceTimersByTimeAsync(250);
      expect(mockNotifications.getPresentedNotificationsAsync).toHaveBeenCalledTimes(2);
      expect(mockNotifications.dismissNotificationAsync).toHaveBeenCalledWith("stale-ask-1");

      // Shell transitions synchronizing -> live without summary change -> schedules another sync.
      registry.set(shellStatusAtom, "live");
      await vi.advanceTimersByTimeAsync(250);
      expect(mockNotifications.getPresentedNotificationsAsync).toHaveBeenCalledTimes(3);
    } finally {
      stop();
    }
  });

  it("marks authoritative state dirty synchronously so a silent dismiss push during the 250 ms coalesce window retains a newly opened request B", async () => {
    const registry = AtomRegistry.make();
    registry.set(catalogAtom, {
      isReady: true,
      entries: new Map([[envA, { environmentId: envA }]]),
    });
    registry.set(connectedIdsAtom, [envA]);
    registry.set(feedAtom, makeAskFeed("req-A"));
    registry.set(shellStatusAtom, "live");
    registry.set(summaryAtom, { count: 1 });
    registry.set(quietShellsAtom, []);

    const presentedForB = [
      {
        request: {
          identifier: "notif-B",
          content: {
            data: {
              environmentId: envA,
              threadId: "thr-1",
              requestId: "req-B",
              kind: "approval",
            },
          },
        },
      },
    ];
    mockNotifications.getPresentedNotificationsAsync.mockResolvedValue(presentedForB);

    const stop = startMobileNotificationDismissSync(registry, () => ({
      threadOnScreen: null,
      onInboxScreen: false,
    }));

    try {
      // Establish initial authoritative snapshot with req-A.
      await vi.advanceTimersByTimeAsync(250);
      mockNotifications.dismissNotificationAsync.mockClear();

      // Replace req-A with req-B on the same thread (still inside the 250 ms coalesce window).
      registry.set(feedAtom, makeAskFeed("req-B"));

      // Immediately deliver a valid v1 thread-wide silent dismiss push before the 250 ms coalesce timer fires.
      mockNotifications.getPresentedNotificationsAsync.mockClear();
      mockNotifications.emitReceived({
        request: {
          identifier: "silent-dismiss-1",
          content: {
            data: {
              v: 1,
              kind: "dismiss",
              eventId: "ev-dismiss-1",
              environmentId: envA,
              threadId: "thr-1",
              sequence: 5,
            },
          },
        },
      });
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();

      // Decoder accepted the push and queried native presented notifications, but because
      // authoritative state is dirty, still-open notif-B MUST NOT be dismissed.
      expect(mockNotifications.getPresentedNotificationsAsync).toHaveBeenCalledTimes(1);
      expect(mockNotifications.dismissNotificationAsync).not.toHaveBeenCalled();

      // Once the 250 ms coalesce timer runs, fresh req-B state reconciles and retains notif-B.
      await vi.advanceTimersByTimeAsync(250);
      expect(mockNotifications.dismissNotificationAsync).not.toHaveBeenCalled();
    } finally {
      stop();
    }
  });
});
