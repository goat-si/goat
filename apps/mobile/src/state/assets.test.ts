import {
  AssetWorkspaceAssetNotFoundError,
  AuthFilesystemReadScope,
  EnvironmentAuthorizationError,
  EnvironmentId,
  ThreadId,
  type AuthSessionState,
} from "@goat/contracts";
import { Goat2PenConnectionTarget } from "@goat/client-runtime/connection";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import { beforeEach, expect, it, vi } from "vite-plus/test";

const state = vi.hoisted(() => ({
  session: null as Pick<AuthSessionState, "authenticated" | "scopes"> | null,
  phase: "connected" as "connected" | "offline",
  assetAtom: {},
  mint: vi.fn(),
  fetchPenAssetToCache: vi.fn(),
  connection: { _tag: "Some", value: { httpBaseUrl: "https://host.test" } } as
    | { _tag: "None" }
    | { _tag: "Some"; value: { target?: unknown; httpBaseUrl: string } },
  assetQuery: vi.fn(),
}));

vi.mock("react", () => ({
  useCallback: <A>(callback: A) => callback,
  useContext: () => ({ get: () => state.connection }),
  useEffect: () => undefined,
}));
vi.mock("@effect/atom-react", () => ({
  RegistryContext: {},
  useAtomValue: (atom: unknown) =>
    atom === state.assetAtom
      ? AsyncResult.success({ relativeUrl: "/api/assets/image.png", expiresAt: 1 })
      : AsyncResult.initial(false),
}));
vi.mock("./session", () => ({
  environmentSession: { sessionStateAtom: () => ({}), preparedConnectionValueAtom: () => ({}) },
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
vi.mock("../connection/runtime", () => ({ connectionAtomRuntime: {} }));
vi.mock("@goat/client-runtime/state/assets", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@goat/client-runtime/state/assets")>()),
  createAssetEnvironmentAtoms: () => ({ createUrl: state.assetQuery }),
}));
vi.mock("./use-atom-query-runner", () => ({ useAtomQueryRunner: () => state.mint }));

import { useRefreshAssetUrl, useAssetUrlState } from "./assets";

const environmentId = EnvironmentId.make("asset-environment");
const threadId = ThreadId.make("asset-thread");
const resource = { _tag: "media-file", threadId, path: "/repo/image.png" } as const;

beforeEach(() => {
  state.connection = { _tag: "Some", value: { httpBaseUrl: "https://host.test" } };
  state.session = null;
  state.phase = "connected";
  state.assetQuery.mockReset().mockReturnValue(state.assetAtom);
  state.mint
    .mockReset()
    .mockResolvedValue(AsyncResult.success({ relativeUrl: "/api/assets/image.png", expiresAt: 1 }));
  state.fetchPenAssetToCache.mockReset().mockResolvedValue("file:///cache/pen-image.png");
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
