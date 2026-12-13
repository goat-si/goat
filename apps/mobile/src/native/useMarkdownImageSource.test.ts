import type { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import { AuthFilesystemReadScope, EnvironmentId } from "@goat2/contracts";
import * as Option from "effect/Option";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  connection: undefined as unknown,
  createUrl: vi.fn(),
  fetchPenAssetToCache: vi.fn(),
}));

vi.mock("react", () => ({
  useCallback: <T>(fn: T) => fn,
  useMemo: <T>(fn: () => T) => fn(),
}));

vi.mock("../state/presentation", () => ({
  useEnvironmentPresentation: () => ({
    isReady: true,
    presentation: { connection: { phase: "connected" } },
  }),
}));

vi.mock("../state/query", () => ({
  useEnvironmentQuery: () => ({
    data: { authenticated: true, scopes: [AuthFilesystemReadScope] },
    error: null,
  }),
}));

vi.mock("../state/assets", () => ({
  assetEnvironment: { createUrl: Symbol("createUrl") },
}));

vi.mock("../state/session", () => ({
  environmentSession: { sessionStateAtom: () => Symbol("session") },
  usePreparedConnection: () => mocks.connection,
}));

vi.mock("../state/use-atom-query-runner", () => ({
  useAtomQueryRunner: () => mocks.createUrl,
}));

vi.mock("../lib/markdownMediaSource", () => ({
  resolveMobileMarkdownMediaSource: () => ({
    access: "environment",
    resource: { _tag: "draft-workspace-file", cwd: "/repo", path: "diagram.png" },
  }),
}));

vi.mock("../connection/penHttpTunnel", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../connection/penHttpTunnel")>();
  return {
    ...actual,
    fetchPenAssetToCache: mocks.fetchPenAssetToCache,
  };
});

import { useMarkdownImageSource } from "./useMarkdownImageSource";

const environmentId = EnvironmentId.make("pen-env");
const penTarget = {
  _tag: "Goat2PenConnectionTarget",
  environmentId,
  label: "Mac Studio",
  connectionId: "pen:aaaaaaaaaaaaaaaaaaaaaaaaaa",
  nodeId: "aaaaaaaaaaaaaaaaaaaaaaaaaa",
  noisePub: "B".repeat(43),
  relays: ["wss://relay.example"],
  phoneKeyRef: "goat.pen.key.aaaaaaaaaaaaaaaaaaaaaaaaaa",
} as unknown as Goat2PenConnectionTarget;

beforeEach(() => {
  mocks.createUrl.mockReset();
  mocks.fetchPenAssetToCache.mockReset();
  mocks.connection = Option.some({ target: penTarget, httpBaseUrl: "http://pen.invalid" });
});

describe("useMarkdownImageSource over Pen", () => {
  it("downloads Pen workspace images into local cache instead of returning http://pen.invalid", async () => {
    mocks.createUrl.mockResolvedValue({
      _tag: "Success",
      value: { relativeUrl: "/api/assets/tok-img/diagram.png" },
    });
    mocks.fetchPenAssetToCache.mockResolvedValue(
      "file:///cache/goat-pen-media-cache/abc123.png",
    );

    const resolve = useMarkdownImageSource({
      environmentId,
      threadId: null,
      workspaceRoot: "/repo",
    });

    const source = await resolve({ href: "diagram.png", alt: "Diagram", title: null });
    expect(source).toEqual({ uri: "file:///cache/goat-pen-media-cache/abc123.png" });
    expect(source?.uri).not.toContain("pen.invalid");
    expect(mocks.fetchPenAssetToCache).toHaveBeenCalledWith({
      target: penTarget,
      relativeUrl: "/api/assets/tok-img/diagram.png",
    });
  });

  it("rejects as offline when environmentId is null", async () => {
    const resolve = useMarkdownImageSource({
      environmentId: null,
      threadId: null,
      workspaceRoot: "/repo",
    });

    await expect(resolve({ href: "diagram.png", alt: "Diagram", title: null })).rejects.toThrow(
      "Markdown image is unavailable while disconnected",
    );
    expect(mocks.createUrl).not.toHaveBeenCalled();
  });
});
