import {
  AssetWorkspaceAssetNotFoundError,
  AuthFilesystemReadScope,
  EnvironmentAuthorizationError,
  EnvironmentId,
  ThreadId,
  TurnItemId,
  type AuthSessionState,
} from "@goat2/contracts";
import { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import * as Cause from "effect/Cause";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

const state = vi.hoisted(() => ({
  session: null as Pick<AuthSessionState, "authenticated" | "scopes"> | null,
  phase: "connected" as "connected" | "offline",
  registry: null as AtomRegistry.AtomRegistry | null,
  observedAtoms: [] as Array<Atom.Atom<unknown>>,
  assetAtom: {},
  assetResult: null as AsyncResult.AsyncResult<
    { readonly relativeUrl: string; readonly expiresAt: number },
    unknown
  > | null,
  inlineAtomResult: null as AsyncResult.AsyncResult<
    | { readonly status: "inline"; readonly dataUrl: string; readonly mimeType: string }
    | { readonly status: "unavailable" }
    | { readonly status: "error" },
    unknown
  > | null,
  mint: vi.fn(),
  fetchPenAssetToCache: vi.fn(),
  connection: { _tag: "Some", value: { httpBaseUrl: "https://host.test" } } as
    | { _tag: "None" }
    | { _tag: "Some"; value: { target?: unknown; httpBaseUrl: string } },
  assetQuery: vi.fn(),
}));

vi.mock("react", () => ({
  useCallback: <A>(callback: A) => callback,
  useContext: () => state.registry ?? { get: () => state.connection },
  useEffect: () => undefined,
}));
vi.mock("@effect/atom-react", () => ({
  RegistryContext: {},
  useAtomValue: (atom: unknown) => {
    if (state.registry !== null) {
      const typedAtom = atom as Atom.Atom<unknown>;
      state.observedAtoms.push(typedAtom);
      return state.registry.get(typedAtom);
    }
    if (atom === state.assetAtom) {
      return (
        state.assetResult ?? AsyncResult.success({ relativeUrl: "/api/assets/image.png", expiresAt: 1 })
      );
    }
    if (
      state.inlineAtomResult !== null &&
      typeof atom === "object" &&
      atom !== null &&
      "__inlineToolImage" in atom
    ) {
      return state.inlineAtomResult;
    }
    return AsyncResult.initial(false);
  },
}));
vi.mock("./session", () => ({
  environmentSession: {
    sessionStateAtom: () => ({}),
    preparedConnectionValueAtom: () => ({}),
    transportSessionValueAtom: () => ({}),
  },
  usePreparedConnection: () => state.connection,
}));
vi.mock("../connection/penHttpTunnel", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../connection/penHttpTunnel")>()),
  fetchPenAssetToCache: state.fetchPenAssetToCache,
}));
vi.mock("./presentation", () => ({
  useEnvironmentPresentation: () => ({
    isReady: true,
    presentation: { connection: { phase: state.phase, error: null } },
  }),
}));
vi.mock("./query", () => ({
  useEnvironmentQuery: () => ({ data: state.session, error: null }),
}));
vi.mock("./projectClones", () => ({ environmentProjectCloneListAtom: () => null }));
vi.mock("../connection/runtime", () => ({
  connectionAtomRuntime: {
    atom: () => ({
      __inlineToolImage: true,
      pipe: () => ({ __inlineToolImage: true }),
    }),
  },
}));
vi.mock("@goat2/client-runtime/state/assets", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@goat2/client-runtime/state/assets")>()),
  createAssetEnvironmentAtoms: () => ({ createUrl: state.assetQuery }),
}));
vi.mock("./use-atom-query-runner", () => ({ useAtomQueryRunner: () => state.mint }));

import { PenAssetHttpError } from "../connection/penHttpTunnel";
import {
  getPenAutoResignTrackedCountForTests,
  setPenAutoResignLimitsForTests,
  useAssetUrlState,
  useRefreshAssetUrl,
} from "./assets";

const environmentId = EnvironmentId.make("asset-environment");
const threadId = ThreadId.make("asset-thread");
const resource = { _tag: "media-file", threadId, path: "/repo/image.png" } as const;

beforeEach(() => {
  state.connection = { _tag: "Some", value: { httpBaseUrl: "https://host.test" } };
  state.session = null;
  state.phase = "connected";
  state.registry = null;
  state.observedAtoms = [];
  state.assetResult = null;
  state.inlineAtomResult = null;
  state.assetQuery.mockReset().mockReturnValue(state.assetAtom);
  state.mint
    .mockReset()
    .mockResolvedValue(AsyncResult.success({ relativeUrl: "/api/assets/image.png", expiresAt: 1 }));
  state.fetchPenAssetToCache.mockReset().mockResolvedValue("file:///cache/pen-image.png");
});

afterEach(() => {
  setPenAutoResignLimitsForTests();
  state.registry?.dispose();
  state.registry = null;
  state.observedAtoms = [];
  vi.restoreAllMocks();
});

it.each(["workspace-file", "media-file"] as const)(
  "keeps %s loading until its file grant resolves",
  (_tag) => {
    expect(useAssetUrlState(environmentId, { ...resource, _tag })).toEqual({ _tag: "Loading" });
    expect(state.assetQuery).not.toHaveBeenCalled();

    state.session = { authenticated: true, scopes: [AuthFilesystemReadScope] };
    expect(useAssetUrlState(environmentId, { ...resource, _tag })).toEqual({
      _tag: "Success",
      expiresAt: 1,
      url: "https://host.test/api/assets/image.png",
    });
  },
);

it("hides host assets with a denied grant while preserving attachments", () => {
  state.session = { authenticated: true, scopes: [] };
  expect(useAssetUrlState(environmentId, resource)).toEqual({
    _tag: "Failure",
    reason: "missing-file-access",
  });
  expect(state.assetQuery).not.toHaveBeenCalled();
  expect(useAssetUrlState(environmentId, { _tag: "attachment", attachmentId: "upload" })).toEqual({
    _tag: "Success",
    expiresAt: 1,
    url: "https://host.test/api/assets/image.png",
  });
});

it("lets the server authorize an explicit refresh before the client grant loads", async () => {
  await expect(useRefreshAssetUrl(environmentId, resource)()).resolves.toBe(
    "https://host.test/api/assets/image.png",
  );
  expect(state.mint).toHaveBeenCalledWith({ environmentId, input: { resource } });

  const denied = new EnvironmentAuthorizationError({
    message: "This connection cannot read host files.",
    requiredScope: AuthFilesystemReadScope,
  });
  state.mint.mockResolvedValue(AsyncResult.failure(Cause.fail(denied)));
  await expect(useRefreshAssetUrl(environmentId, resource)()).resolves.toBeNull();
});

it("resolves fresh capabilities against the destination connection that answered after reconnect", async () => {
  const pending =
    Promise.withResolvers<
      ReturnType<typeof AsyncResult.success<{ relativeUrl: string; expiresAt: number }>>
    >();
  state.mint.mockReturnValue(pending.promise);
  const url = useRefreshAssetUrl(environmentId, resource)();
  state.connection = { _tag: "Some", value: { httpBaseUrl: "https://reconnected.test" } };
  pending.resolve(AsyncResult.success({ relativeUrl: "/api/assets/fresh", expiresAt: 2 }));
  await expect(url).resolves.toBe("https://reconnected.test/api/assets/fresh");
  expect(state.mint).toHaveBeenCalledWith({ environmentId, input: { resource } });
});

it("does not return an old capability after disconnecting during signing", async () => {
  state.mint.mockImplementation(async () => {
    state.connection = { _tag: "None" };
    return AsyncResult.success({ relativeUrl: "/api/assets/stale", expiresAt: 2 });
  });
  await expect(useRefreshAssetUrl(environmentId, resource)()).resolves.toBeNull();
  state.mint.mockClear();
  await expect(useRefreshAssetUrl(environmentId, resource)()).resolves.toBeNull();
  expect(state.mint).not.toHaveBeenCalled();
});

it("reports a missing file to preview while preserving disconnect handling", async () => {
  const missing = new AssetWorkspaceAssetNotFoundError({
    resource,
    checkedPath: "/repo/missing.png",
  });
  state.mint.mockResolvedValue(AsyncResult.failure(Cause.fail(missing)));
  await expect(useRefreshAssetUrl(environmentId, resource, { reportError: true })()).rejects.toBe(
    missing,
  );
  state.connection = { _tag: "None" };
  await expect(
    useRefreshAssetUrl(environmentId, resource, { reportError: true })(),
  ).resolves.toBeNull();
});

it("enforces known filesystem:read denial on Pen refresh while keeping direct HTTP server authorization", async () => {
  const penTarget = new Goat2PenConnectionTarget({
    environmentId,
    label: "Mac Studio",
    connectionId: "pen:aaaaaaaaaaaaaaaaaaaaaaaaaa",
    nodeId: "aaaaaaaaaaaaaaaaaaaaaaaaaa",
    noisePub: "B".repeat(43),
    relays: ["wss://relay.example"],
    phoneKeyRef: "goat.pen.key.aaaaaaaaaaaaaaaaaaaaaaaaaa",
  });

  // Direct HTTP still delegates explicit refresh to the server even when client session lacks scope.
  state.session = { authenticated: true, scopes: [] };
  await expect(useRefreshAssetUrl(environmentId, resource)()).resolves.toBe(
    "https://host.test/api/assets/image.png",
  );
  expect(state.mint).toHaveBeenCalledTimes(1);

  // Pen refresh blocks workspace files before signing or downloading when filesystem:read is denied.
  state.mint.mockClear();
  state.fetchPenAssetToCache.mockClear();
  state.connection = {
    _tag: "Some",
    value: { target: penTarget, httpBaseUrl: "http://pen.invalid" },
  };
  await expect(useRefreshAssetUrl(environmentId, resource)()).resolves.toBeNull();
  await expect(
    useRefreshAssetUrl(environmentId, resource, { reportError: true })(),
  ).rejects.toBeInstanceOf(EnvironmentAuthorizationError);
  expect(state.mint).not.toHaveBeenCalled();
  expect(state.fetchPenAssetToCache).not.toHaveBeenCalled();

  // Attachments do not require filesystem:read and continue working over Pen.
  await expect(
    useRefreshAssetUrl(environmentId, { _tag: "attachment", attachmentId: "att-1" })(),
  ).resolves.toBe("file:///cache/pen-image.png");
  expect(state.mint).toHaveBeenCalledTimes(1);
  expect(state.fetchPenAssetToCache).toHaveBeenCalledTimes(1);

  // When session grants filesystem:read, Pen refresh allows workspace files automatically.
  state.mint.mockClear();
  state.fetchPenAssetToCache.mockClear();
  state.session = { authenticated: true, scopes: [AuthFilesystemReadScope] };
  await expect(useRefreshAssetUrl(environmentId, resource)()).resolves.toBe(
    "file:///cache/pen-image.png",
  );
  expect(state.mint).toHaveBeenCalledTimes(1);
  expect(state.fetchPenAssetToCache).toHaveBeenCalledTimes(1);
});

it("resolves inline-only Pen tool-output images as data URLs without Pen HTTP tunnel caching and reports unavailable ones explicitly", () => {
  const penTarget = new Goat2PenConnectionTarget({
    environmentId,
    label: "Mac Studio",
    connectionId: "pen:aaaaaaaaaaaaaaaaaaaaaaaaaa",
    nodeId: "aaaaaaaaaaaaaaaaaaaaaaaaaa",
    noisePub: "B".repeat(43),
    relays: ["wss://relay.example"],
    phoneKeyRef: "goat.pen.key.aaaaaaaaaaaaaaaaaaaaaaaaaa",
  });
  const toolImageResource = {
    _tag: "tool-output-image" as const,
    threadId,
    itemId: TurnItemId.make("inline-item-1"),
    index: 0,
  };
  state.connection = {
    _tag: "Some",
    value: { target: penTarget, httpBaseUrl: "http://pen.invalid" },
  };
  state.assetResult = AsyncResult.failure(
    Cause.fail(new AssetWorkspaceAssetNotFoundError({ resource: toolImageResource })),
  );
  state.inlineAtomResult = AsyncResult.success({
    status: "inline",
    dataUrl: "data:image/png;base64,AAAA",
    mimeType: "image/png",
  });

  expect(useAssetUrlState(environmentId, toolImageResource)).toEqual({
    _tag: "Success",
    url: "data:image/png;base64,AAAA",
    expiresAt: Number.MAX_SAFE_INTEGER,
  });
  expect(state.fetchPenAssetToCache).not.toHaveBeenCalled();

  state.inlineAtomResult = AsyncResult.success({ status: "unavailable" });
  expect(useAssetUrlState(environmentId, toolImageResource)).toEqual({
    _tag: "Failure",
    reason: "tool-image-unavailable",
  });

  // Transient transport errors preserve generic failure so retry remains available.
  state.inlineAtomResult = AsyncResult.success({ status: "error" });
  expect(useAssetUrlState(environmentId, toolImageResource)).toEqual({
    _tag: "Failure",
    reason: "failed",
  });
});

function createPenRetryHarness() {
  const penTarget = new Goat2PenConnectionTarget({
    environmentId,
    label: "Mac Studio",
    connectionId: "pen:aaaaaaaaaaaaaaaaaaaaaaaaaa",
    nodeId: "aaaaaaaaaaaaaaaaaaaaaaaaaa",
    noisePub: "B".repeat(43),
    relays: ["wss://relay.example"],
    phoneKeyRef: "goat.pen.key.aaaaaaaaaaaaaaaaaaaaaaaaaa",
  });
  const registry = AtomRegistry.make({
    scheduleTask: (task) => {
      queueMicrotask(task);
      return () => {};
    },
  });
  state.registry = registry;
  state.connection = {
    _tag: "Some",
    value: { target: penTarget, httpBaseUrl: "http://pen.invalid" },
  };
  const mintAtoms = new Map<
    string,
    Atom.Atom<AsyncResult.AsyncResult<{ readonly relativeUrl: string; readonly expiresAt: number }, unknown>>
  >();
  const mintCounts = new Map<string, number>();
  state.assetQuery.mockImplementation(
    (target: { readonly input: { readonly resource: { readonly attachmentId?: string } } }) => {
      const id = target.input.resource.attachmentId ?? "unknown";
      let atom = mintAtoms.get(id);
      if (atom === undefined) {
        atom = Atom.make(() => {
          const next = (mintCounts.get(id) ?? 0) + 1;
          mintCounts.set(id, next);
          return AsyncResult.success({
            relativeUrl: `/api/assets/${id}-${next}/image.png`,
            expiresAt: Number.MAX_SAFE_INTEGER,
          });
        }).pipe(Atom.keepAlive);
        mintAtoms.set(id, atom);
      }
      return atom;
    },
  );

  async function mountUntilSettled(attachmentId: string): Promise<void> {
    const attachment = { _tag: "attachment" as const, attachmentId };
    const subscription: { unsubPen: (() => void) | null; activePenAtom: Atom.Atom<unknown> | null } = {
      unsubPen: null,
      activePenAtom: null,
    };

    const syncRender = () => {
      state.observedAtoms = [];
      useAssetUrlState(environmentId, attachment);
      const nextPenAtom = state.observedAtoms.at(-1) ?? null;
      if (nextPenAtom !== subscription.activePenAtom) {
        subscription.unsubPen?.();
        subscription.activePenAtom = nextPenAtom;
        subscription.unsubPen =
          nextPenAtom !== null ? registry.subscribe(nextPenAtom, () => undefined) : null;
      }
    };

    syncRender();
    const mintAtom = mintAtoms.get(attachmentId);
    const unsubMint = mintAtom !== undefined ? registry.subscribe(mintAtom, syncRender) : () => {};

    try {
      for (let i = 0; i < 40; i += 1) {
        await new Promise((resolve) => setTimeout(resolve, 0));
        const result =
          subscription.activePenAtom !== null
            ? (registry.get(subscription.activePenAtom) as AsyncResult.AsyncResult<unknown, unknown>)
            : null;
        if (result !== null && !AsyncResult.isInitial(result) && !result.waiting) {
          // Allow one extra tick so any auto-resign refresh has a chance to re-mount.
          const countBefore = mintCounts.get(attachmentId) ?? 0;
          await new Promise((resolve) => setTimeout(resolve, 0));
          if ((mintCounts.get(attachmentId) ?? 0) === countBefore) {
            break;
          }
        }
      }
    } finally {
      subscription.unsubPen?.();
      unsubMint();
    }
  }

  return { registry, mintCounts, mountUntilSettled };
}

it("expires failed Pen retry keys after the retry TTL while preserving one automatic re-sign per asset", async () => {
  let now = 1_700_000_000_000;
  vi.spyOn(Date, "now").mockImplementation(() => now);
  const { registry, mintCounts, mountUntilSettled } = createPenRetryHarness();
  state.fetchPenAssetToCache.mockRejectedValue(new PenAssetHttpError(404));

  // Initial mount: fails 404, auto-resigns once, fails again, stops at 2 mints.
  await mountUntilSettled("att-expire-1");
  expect(mintCounts.get("att-expire-1")).toBe(2);
  expect(getPenAutoResignTrackedCountForTests(registry)).toBe(1);

  // Remount before TTL: retry state still suppresses another auto-resign.
  now += 5 * 60_000;
  await mountUntilSettled("att-expire-1");
  expect(mintCounts.get("att-expire-1")).toBe(2);
  expect(getPenAutoResignTrackedCountForTests(registry)).toBe(1);

  // Advance past TTL: subsequent Pen asset success prunes expired keys down to 0.
  now += 60 * 60_000;
  state.fetchPenAssetToCache.mockResolvedValueOnce("file:///cache/healthy.png");
  await mountUntilSettled("att-healthy");
  expect(getPenAutoResignTrackedCountForTests(registry)).toBe(0);

  // Remounting the previously failed asset after expiry retries once and stops again.
  await mountUntilSettled("att-expire-1");
  expect(mintCounts.get("att-expire-1")).toBe(3);
  expect(getPenAutoResignTrackedCountForTests(registry)).toBe(1);
});

it("bounds retained failed Pen retry keys via LRU eviction while keeping recent failed assets capped to one retry", async () => {
  const { registry, mintCounts, mountUntilSettled } = createPenRetryHarness();
  state.fetchPenAssetToCache.mockRejectedValue(new PenAssetHttpError(404));

  await mountUntilSettled("att-lru-0");
  expect(mintCounts.get("att-lru-0")).toBe(2);

  for (let i = 1; i <= 260; i += 1) {
    await mountUntilSettled(`att-lru-${i}`);
    expect(mintCounts.get(`att-lru-${i}`)).toBe(2);
  }
  expect(getPenAutoResignTrackedCountForTests(registry)).toBe(256);

  // Most recent failed asset is still retained and does not auto-resign again on remount.
  await mountUntilSettled("att-lru-260");
  expect(mintCounts.get("att-lru-260")).toBe(2);

  // Oldest failed asset was evicted once the table hit its cap, so remounting allows 1 fresh retry.
  await mountUntilSettled("att-lru-0");
  expect(mintCounts.get("att-lru-0")).toBe(3);
  expect(getPenAutoResignTrackedCountForTests(registry)).toBe(256);
});

it("evicts least-recently-used failed Pen retry keys while retaining recently accessed ones", async () => {
  setPenAutoResignLimitsForTests({ maxEntries: 3 });
  const { registry, mintCounts, mountUntilSettled } = createPenRetryHarness();
  state.fetchPenAssetToCache.mockRejectedValue(new PenAssetHttpError(404));

  await mountUntilSettled("att-a");
  await mountUntilSettled("att-b");
  await mountUntilSettled("att-c");
  expect(getPenAutoResignTrackedCountForTests(registry)).toBe(3);

  // Access att-a again: still capped (no re-mint) and promoted to most-recently-used.
  await mountUntilSettled("att-a");
  expect(mintCounts.get("att-a")).toBe(2);

  // Adding att-d evicts att-b (least-recently-used), keeping att-c, att-a, att-d.
  await mountUntilSettled("att-d");
  expect(getPenAutoResignTrackedCountForTests(registry)).toBe(3);

  // att-a is still retained (no re-mint), while evicted att-b gets 1 fresh retry.
  await mountUntilSettled("att-a");
  expect(mintCounts.get("att-a")).toBe(2);
  await mountUntilSettled("att-b");
  expect(mintCounts.get("att-b")).toBe(3);
  expect(getPenAutoResignTrackedCountForTests(registry)).toBe(3);
});

it("clears non-retryable Pen refresh errors immediately and expires standalone 404 refresh keys", async () => {
  let now = 1_700_000_000_000;
  vi.spyOn(Date, "now").mockImplementation(() => now);
  setPenAutoResignLimitsForTests({ maxEntries: 2, ttlMs: 1_000 });

  const penTarget = new Goat2PenConnectionTarget({
    environmentId,
    label: "Mac Studio",
    connectionId: "pen:aaaaaaaaaaaaaaaaaaaaaaaaaa",
    nodeId: "aaaaaaaaaaaaaaaaaaaaaaaaaa",
    noisePub: "B".repeat(43),
    relays: ["wss://relay.example"],
    phoneKeyRef: "goat.pen.key.aaaaaaaaaaaaaaaaaaaaaaaaaa",
  });
  const registry = { get: () => state.connection, dispose: () => undefined };
  state.registry = registry as unknown as AtomRegistry.AtomRegistry;
  state.connection = {
    _tag: "Some",
    value: { target: penTarget, httpBaseUrl: "http://pen.invalid" },
  };
  const att1 = { _tag: "attachment" as const, attachmentId: "att-refresh-1" };
  const att2 = { _tag: "attachment" as const, attachmentId: "att-refresh-2" };
  const att3 = { _tag: "attachment" as const, attachmentId: "att-refresh-3" };

  // Non-retryable (500) failure clears its explicitRetryUrl entry immediately.
  state.fetchPenAssetToCache.mockRejectedValueOnce(new PenAssetHttpError(500));
  await expect(useRefreshAssetUrl(environmentId, att1)()).resolves.toBeNull();
  expect(getPenAutoResignTrackedCountForTests(registry)).toBe(0);

  // Standalone 404 failures are still bounded by maxEntries and expire after TTL.
  state.fetchPenAssetToCache.mockRejectedValue(new PenAssetHttpError(404));
  await expect(useRefreshAssetUrl(environmentId, att1)()).resolves.toBeNull();
  await expect(useRefreshAssetUrl(environmentId, att2)()).resolves.toBeNull();
  await expect(useRefreshAssetUrl(environmentId, att3)()).resolves.toBeNull();
  expect(getPenAutoResignTrackedCountForTests(registry)).toBe(2);

  // After TTL, a successful refresh prunes expired entries down to 0.
  now += 2_000;
  state.fetchPenAssetToCache.mockResolvedValueOnce("file:///cache/recovered.png");
  await expect(useRefreshAssetUrl(environmentId, att1)()).resolves.toBe("file:///cache/recovered.png");
  expect(getPenAutoResignTrackedCountForTests(registry)).toBe(0);
  state.registry = null;
});

it("keys a resolved Pen asset by the phone key reference and its epoch, so a signed-out key's URL is never reused", async () => {
  const { PenAssetFileKey } = await import("./assets");
  const { retirePenOwnerMedia } = await import("../connection/penHttpTunnel");
  const { Equal, Hash } = await import("effect");
  const base = {
    environmentId: EnvironmentId.make("pen-env-retire"),
    label: "Build box",
    connectionId: "pen:aaaaaaaaaaaaaaaaaaaaaaaaaa",
    nodeId: "aaaaaaaaaaaaaaaaaaaaaaaaaa",
    noisePub: "B".repeat(43),
    relays: ["wss://relay.example"],
  };
  const account = new Goat2PenConnectionTarget({ ...base, phoneKeyRef: "goat.mobile.cloud.noiseKey.v1" });
  const self = new Goat2PenConnectionTarget({ ...base, phoneKeyRef: "goat.pen.key.aaaaaaaaaaaaaaaaaaaaaaaaaa" });
  const path = "/api/assets/t/clip.mp4";
  const before = new PenAssetFileKey(account, path, null, null);
  expect(Equal.equals(before, new PenAssetFileKey(account, path, null, null))).toBe(true);
  expect(Equal.equals(before, new PenAssetFileKey(self, path, null, null))).toBe(false);
  // The epoch moves synchronously; the native part of the retirement has no module here.
  await retirePenOwnerMedia("goat.mobile.cloud.noiseKey.v1").catch(() => undefined);
  const after = new PenAssetFileKey(account, path, null, null);
  expect(Equal.equals(before, after)).toBe(false);
  expect(Hash.hash(before)).not.toBe(Hash.hash(after));
  expect(Equal.equals(new PenAssetFileKey(self, path, null, null), new PenAssetFileKey(self, path, null, null))).toBe(true);
});
