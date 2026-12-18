import { RegistryContext } from "@effect/atom-react";
import { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import {
  AuthDiagnosticsReadScope,
  AuthFilesystemReadScope,
  AuthOrchestrationOperateScope,
  AuthOrchestrationReadScope,
  authScopeResponse,
  EnvironmentId,
  ThreadId,
  type SessionGrantInput,
} from "@goat2/contracts";
import { MISSING_FILE_ACCESS_MESSAGE } from "@goat2/client-runtime/state/assets";
import * as Option from "effect/Option";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => {
  const files = new Map<string, Uint8Array>();
  const deletedFiles: string[] = [];
  const mintByResource = new Map<string, { relativeUrl: string; expiresAt: number }>();
  const mintAtomByResource = new Map<string, Atom.Atom<AsyncResult.AsyncResult<{ relativeUrl: string; expiresAt: number }, unknown>>>();
  let connectionPhase: "connected" | "offline" | "reconnecting" = "connected";
  let sessionData: SessionGrantInput = {
    authenticated: true,
    scopes: [],
  };
  let preparedConnection: Option.Option<{ readonly target: unknown; readonly httpBaseUrl: string }> =
    { _tag: "None" } as Option.Option<{ readonly target: unknown; readonly httpBaseUrl: string }>;
  const fetchToSink = vi.fn();
  const cancelOpen = vi.fn();
  const isMediaProxyAvailable = vi.fn();
  const registerMediaProxyRoute = vi.fn();
  const mintRefresh = vi.fn();
  const getItemAsync = vi.fn();
  const allowedRelays = vi.fn();
  const imageProps: Array<{ testId: string; uri: string | undefined }> = [];
  const videoProps: Array<{ uri: string | null; unavailable: boolean; thumbnailKey: string }> = [];

  return {
    files,
    deletedFiles,
    mintByResource,
    mintAtomByResource,
    get connectionPhase() {
      return connectionPhase;
    },
    set connectionPhase(value: "connected" | "offline" | "reconnecting") {
      connectionPhase = value;
    },
    get sessionData() {
      return sessionData;
    },
    set sessionData(value: SessionGrantInput) {
      sessionData = value;
    },
    get preparedConnection() {
      return preparedConnection;
    },
    set preparedConnection(
      value: Option.Option<{ readonly target: unknown; readonly httpBaseUrl: string }>,
    ) {
      preparedConnection = value;
    },
    fetchToSink,
    cancelOpen,
    isMediaProxyAvailable,
    registerMediaProxyRoute,
    mintRefresh,
    getItemAsync,
    allowedRelays,
    imageProps,
    videoProps,
  };
});

vi.mock("expo-secure-store", () => ({
  getItemAsync: mocks.getItemAsync,
}));

// The disk cache binds a file to the two peers. Use real SHA-256 in the JS test host.
vi.mock("expo-crypto", async () => {
  const { createHash } = await import("node:crypto");
  return {
    CryptoDigestAlgorithm: { SHA256: "SHA-256" },
    digestStringAsync: async (algorithm: string, input: string) =>
      createHash(algorithm).update(input).digest("hex"),
  };
});

// Mobile Pen L3-A: media runs on GoatPenRs.HttpMedia only (the double installed in beforeEach).

vi.mock("../../connection/penRelays", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../connection/penRelays")>()),
  loadPenRelays: mocks.allowedRelays,
}));
vi.mock("../../connection/penShell", () => ({ goFreeLanCandidates: async (_nodeId: string) => [] }));

vi.mock("expo-file-system", () => {
  class Directory {
    readonly uri: string;
    constructor(...parts: Array<string | Directory>) {
      this.uri = parts.map((p) => (typeof p === "string" ? p : p.uri)).join("/");
    }
    create(): void {}
  }
  class File {
    readonly uri: string;
    constructor(parent: Directory | string, name?: string) {
      const base = typeof parent === "string" ? parent : parent.uri;
      this.uri = name ? `${base}/${name}` : base;
    }
    get exists(): boolean {
      return mocks.files.has(this.uri);
    }
    get size(): number {
      return mocks.files.get(this.uri)?.byteLength ?? 0;
    }
    async bytes(): Promise<Uint8Array> {
      return mocks.files.get(this.uri) ?? new Uint8Array();
    }
    async move(destination: File | Directory): Promise<void> {
      const targetUri =
        destination instanceof Directory
          ? `${destination.uri}/${this.uri.split("/").at(-1) ?? ""}`
          : destination.uri;
      const data = mocks.files.get(this.uri);
      if (data === undefined) throw new Error("Source file does not exist");
      mocks.files.delete(this.uri);
      mocks.files.set(targetUri, data);
    }
    delete(): void {
      mocks.deletedFiles.push(this.uri);
      mocks.files.delete(this.uri);
    }
  }
  return { Directory, File, Paths: { cache: "file:///cache" } };
});

vi.mock("../../state/session", () => ({
  environmentSession: {
    sessionStateAtom: () => Atom.make(AsyncResult.initial(false)),
    preparedConnectionValueAtom: () => Atom.make(mocks.preparedConnection),
  },
  usePreparedConnection: () => mocks.preparedConnection,
}));

vi.mock("../../state/presentation", () => ({
  environmentPresentations: {
    presentationsAtom: Atom.make(new Map()),
  },
  useEnvironmentPresentation: () => ({
    isReady: true,
    presentation: { connection: { phase: mocks.connectionPhase, error: null } },
  }),
}));

vi.mock("../../state/query", () => ({
  useEnvironmentQuery: () => ({
    data: mocks.sessionData,
    error: null,
  }),
}));

vi.mock("../../state/projectClones", () => ({
  environmentProjectCloneListAtom: () => Atom.make([]),
}));

vi.mock("../../connection/runtime", () => ({
  connectionAtomRuntime: {},
}));

vi.mock("@goat2/client-runtime/state/assets", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@goat2/client-runtime/state/assets")>();
  return {
    ...actual,
    createAssetEnvironmentAtoms: () => ({
      createUrl: (target: { readonly environmentId: EnvironmentId; readonly input: { readonly resource: unknown } }) => {
        const key = JSON.stringify([target.environmentId, target.input.resource]);
        let atom = mocks.mintAtomByResource.get(key);
        if (atom === undefined) {
          atom = Atom.make(() => {
            const entry = mocks.mintByResource.get(key);
            return entry ? AsyncResult.success(entry) : AsyncResult.initial(true);
          });
          mocks.mintAtomByResource.set(key, atom);
        }
        return atom;
      },
    }),
  };
});

vi.mock("../../state/use-atom-query-runner", () => ({
  useAtomQueryRunner: () => mocks.mintRefresh,
}));

vi.mock("../../state/atom-registry", () => ({
  appAtomRegistry: {
    get: () => mocks.preparedConnection,
  },
}));

vi.mock("expo-image", () => ({
  Image: (props: { source: { uri?: string }; onLoad?: (e: { source: { width: number; height: number } }) => void; onError?: () => void }) => {
    const uri = props.source?.uri;
    mocks.imageProps.push({ testId: "expo-image", uri });
    // Mirror iOS/Android native networking: http://pen.invalid is never routable by ExpoImage.
    if (uri && /^https?:\/\/pen\.invalid\b/i.test(uri)) {
      return <img data-broken-pen-url="true" src={uri} />;
    }
    return <img data-rendered="true" src={uri} />;
  },
}));

vi.mock("../../components/MediaVideoPlayer", () => ({
  MediaVideoPlayer: (props: {
    uri: string | null;
    unavailable?: boolean;
    thumbnailKey: string;
    resolvePlaybackUri?: () => Promise<string | null>;
  }) => {
    mocks.videoProps.push({
      uri: props.uri,
      unavailable: props.unavailable === true,
      thumbnailKey: props.thumbnailKey,
    });
    const brokenPen = props.uri !== null && /^https?:\/\/pen\.invalid\b/i.test(props.uri);
    return (
      <video
        data-uri={props.uri ?? ""}
        data-unavailable={String(props.unavailable === true)}
        data-broken-pen-url={String(brokenPen)}
        data-rendered={String(props.uri !== null && !props.unavailable && !brokenPen)}
      />
    );
  },
}));

vi.mock("uniwind", () => ({ useResolveClassNames: () => ({}) }));
vi.mock("expo/fetch", () => ({ fetch: vi.fn() }));
vi.mock("react-native-svg", () => ({ parse: vi.fn(), SvgAst: () => null }));
vi.mock("react-native", () => ({
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Pressable: ({
    children,
    onPress,
    accessibilityLabel,
    disabled,
  }: {
    children?: ReactNode;
    onPress?: () => void;
    accessibilityLabel?: string;
    disabled?: boolean;
  }) => (
    <button aria-label={accessibilityLabel} disabled={disabled} onClick={onPress}>
      {children}
    </button>
  ),
  StyleSheet: { absoluteFill: {} },
}));
vi.mock("../../components/ui/AppText", () => ({ AppText: "span" }));
vi.mock("../../components/ui/AppActivityIndicator", () => ({
  AppActivityIndicator: () => <span data-loading="true">Loading</span>,
}));
vi.mock("../../components/FilePreviewGallery", () => ({
  useFilePreviewGallery: () => (value: unknown) => value,
}));
vi.mock("../../components/MediaActionsMenu", () => ({
  MediaActionsMenu: ({ children }: { children?: ReactNode }) => children,
}));
vi.mock("../../components/ui/NativePresentation", () => ({
  PresentationSource: ({ children }: { children?: ReactNode }) => children,
}));
vi.mock("../../state/mediaActions", () => ({
  useMediaActions: () => ({ actions: [] }),
}));

import { setPenHttpMediaNativeForTests, type PenHttpMediaNative } from "../../connection/penHttpMediaBackend";
import { resetPenMediaCacheForTests } from "../../connection/penHttpTunnel";
import { penServicesLaunch, resetPenServicesSwitchForTests } from "../../lib/penServicesSwitch";
import { loadCrypto, loadFileSystem } from "../../native/lazyNativeModules";
import { createMemoryKvBackend } from "../../persistence/hot-shell-store";
import { useRefreshAssetUrl } from "../../state/assets";
import { MessageAttachmentImage } from "./MessageAttachmentImage";
import { ThreadMarkdownImage } from "./ThreadMarkdownImage";
import { ThreadMarkdownVideo, ThreadMediaVisibleContext } from "./ThreadMarkdownVideo";

const environmentId = EnvironmentId.make("pen-env-1");
const threadId = ThreadId.make("thread-media-1");
const penTarget = new Goat2PenConnectionTarget({
  environmentId,
  label: "Mac Studio",
  connectionId: "pen:aaaaaaaaaaaaaaaaaaaaaaaaaa",
  nodeId: "aaaaaaaaaaaaaaaaaaaaaaaaaa",
  noisePub: "B".repeat(43),
  relays: ["wss://relay.example"],
  phoneKeyRef: "goat.pen.key.aaaaaaaaaaaaaaaaaaaaaaaaaa",
});

const imageAttachmentResource = {
  _tag: "attachment" as const,
  attachmentId: "att-img-1",
  fileName: "photo.png",
  mimeType: "image/png",
};
const markdownImageResource = {
  _tag: "media-file" as const,
  threadId,
  path: "/repo/diagram.png",
};
const videoAttachmentResource = {
  _tag: "attachment" as const,
  attachmentId: "att-vid-1",
  fileName: "clip.mp4",
  mimeType: "video/mp4",
};

let registry: AtomRegistry.AtomRegistry;
let container: HTMLDivElement;
let root: Root;

function ThreadMediaHarness() {
  return (
    <RegistryContext.Provider value={registry}>
      <ThreadMediaVisibleContext value={true}>
        <div data-testid="thread-media-root">
          <div data-testid="att-image">
            <MessageAttachmentImage
              environmentId={environmentId}
              attachmentId="att-img-1"
              name="photo.png"
              mimeType="image/png"
              className="h-32 w-32"
              onPressPreview={() => undefined}
            />
          </div>
          <div data-testid="md-image">
            <ThreadMarkdownImage
              environmentId={environmentId}
              resource={markdownImageResource}
              alt="Diagram"
              onPressPreview={() => undefined}
            />
          </div>
          <div data-testid="att-video">
            <ThreadMarkdownVideo
              source={{
                type: "media",
                name: "clip.mp4",
                mimeType: "video/mp4",
                environmentId,
                resource: videoAttachmentResource,
              }}
              environmentId={environmentId}
            />
          </div>
        </div>
      </ThreadMediaVisibleContext>
    </RegistryContext.Provider>
  );
}

async function flushReactMicrotasks(turns = 6): Promise<void> {
  await act(async () => {
    for (let i = 0; i < turns; i += 1) {
      await Promise.resolve();
    }
  });
}

async function waitForAct(assertion: () => void): Promise<void> {
  await vi.waitFor(async () => {
    await flushReactMicrotasks(2);
    assertion();
  });
}

beforeAll(async () => {
  // Preload lazy dynamic imports outside per-test waitFor budgets so cold Vite/Babel transforms
  // under CI load never stall the first test's 1 s waitFor window.
  await Promise.all([
    import("../../persistence/namespaced-secure-store"),
    loadFileSystem(),
    loadCrypto(),
  ]);
});

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  setPenHttpMediaNativeForTests(fakeHttpMedia());
  resetPenServicesSwitchForTests();
  penServicesLaunch({
    kv: createMemoryKvBackend(),
    isDurable: () => true,
    isForeground: () => true,
    subscribeAppState: () => ({ remove: () => undefined }),
    native: () => ({ HttpMedia: { version: () => 1 } }),
    reportError: (error) => {
      throw error;
    },
  });
  resetPenMediaCacheForTests();
  mocks.files.clear();
  mocks.deletedFiles.length = 0;
  mocks.mintByResource.clear();
  mocks.mintAtomByResource.clear();
  mocks.imageProps.length = 0;
  mocks.videoProps.length = 0;
  mocks.connectionPhase = "connected";
  mocks.sessionData = {
    authenticated: true,
    scopes: [AuthFilesystemReadScope],
  };
  mocks.preparedConnection = Option.some({
    target: penTarget,
    httpBaseUrl: "http://pen.invalid",
  });
  mocks.getItemAsync.mockReset().mockResolvedValue("A".repeat(43));
  mocks.allowedRelays.mockReset().mockResolvedValue(["wss://relay.example"]);
  mocks.cancelOpen.mockReset().mockResolvedValue(undefined);
  mocks.fetchToSink.mockReset();
  mocks.isMediaProxyAvailable.mockReset().mockReturnValue(false);
  mocks.registerMediaProxyRoute.mockReset();
  mocks.mintRefresh.mockReset();

  mocks.mintByResource.set(JSON.stringify([environmentId, imageAttachmentResource]), {
    relativeUrl: "/api/assets/tok-img-1/photo.png",
    expiresAt: Date.now() + 3_600_000,
  });
  mocks.mintByResource.set(JSON.stringify([environmentId, markdownImageResource]), {
    relativeUrl: "/api/assets/tok-md-1/diagram.png",
    expiresAt: Date.now() + 3_600_000,
  });
  mocks.mintByResource.set(JSON.stringify([environmentId, videoAttachmentResource]), {
    relativeUrl: "/api/assets/tok-vid-1/clip.mp4",
    expiresAt: Date.now() + 3_600_000,
  });

  registry = AtomRegistry.make({
    scheduleTask: (task) => {
      queueMicrotask(task);
      return () => {};
    },
  });
  container = document.createElement("div");
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  registry.dispose();
  resetPenMediaCacheForTests();
  resetPenServicesSwitchForTests();
});

/**
 * A fake GoatPenRs.HttpMedia over the shared spies (JSON in, JSON out). Rust always offers the loopback media proxy;
 * `mocks.isMediaProxyAvailable` false makes its route registration fail, which falls back to a cached download.
 */
function fakeHttpMedia(): PenHttpMediaNative {
  return {
    version: () => 1,
    started: () => true,
    compiledRelays: () => ["wss://relay.example"],
    ownerGeneration: () => 1,
    fetchToSink: async (json) => JSON.stringify(await mocks.fetchToSink(JSON.parse(json))),
    upload: async () => {
      throw new Error("no upload in this test");
    },
    registerMediaProxyRoute: async (json) => {
      if (!mocks.isMediaProxyAvailable()) throw new Error("the media proxy did not start (test)");
      return JSON.stringify({ url: await mocks.registerMediaProxyRoute(JSON.parse(json)) });
    },
    unregisterMediaProxyRoute: () => undefined,
    cancel: (requestId) => {
      void mocks.cancelOpen(requestId);
      return true;
    },
    evict: () => 0,
    commitOwnerRetirement: () => 2,
    sweepOwner: () => 0,
  };
}

describe("mobile thread media remount over Pen", () => {
  it("renders valid local file:// sources for images and videos on first mount and after unmount -> remount", async () => {
    mocks.fetchToSink.mockImplementation(async (opts: { sinkPath: string; path: string }) => {
      mocks.files.set(opts.sinkPath, new Uint8Array([1, 2, 3, 4]));
      return {
        status: 200,
        headers: {},
        contentType: opts.path.endsWith(".mp4") ? "video/mp4" : "image/png",
        bytesWritten: 4,
      };
    });

    // 1. First entry into thread.
    await act(async () => root.render(<ThreadMediaHarness />));
    await waitForAct(() => {
      const attImg = container.querySelector('[data-testid="att-image"] img');
      const mdImg = container.querySelector('[data-testid="md-image"] img');
      const attVid = container.querySelector('[data-testid="att-video"] video');
      expect(attImg?.getAttribute("data-rendered")).toBe("true");
      expect(mdImg?.getAttribute("data-rendered")).toBe("true");
      expect(attVid?.getAttribute("data-rendered")).toBe("true");
    });

    const firstAttImgSrc = container.querySelector('[data-testid="att-image"] img')?.getAttribute("src");
    const firstMdImgSrc = container.querySelector('[data-testid="md-image"] img')?.getAttribute("src");
    const firstVidSrc = container.querySelector('[data-testid="att-video"] video')?.getAttribute("data-uri");
    expect(firstAttImgSrc).toMatch(/^file:\/\/\/cache\/goat-pen-media-cache\/[0-9a-f]{64}\.png$/);
    expect(firstMdImgSrc).toMatch(/^file:\/\/\/cache\/goat-pen-media-cache\/.+\.png$/);
    expect(firstVidSrc).toMatch(/^file:\/\/\/cache\/goat-pen-media-cache\/.+\.mp4$/);
    expect(mocks.fetchToSink).toHaveBeenCalledTimes(3);

    // 2. Leave thread (unmount entire thread view).
    await act(async () => root.render(null));
    expect(container.querySelector('[data-testid="thread-media-root"]')).toBeNull();

    // 3. Re-enter the same thread (remount).
    await act(async () => root.render(<ThreadMediaHarness />));
    await waitForAct(() => {
      const attImg = container.querySelector('[data-testid="att-image"] img');
      const mdImg = container.querySelector('[data-testid="md-image"] img');
      const attVid = container.querySelector('[data-testid="att-video"] video');
      expect(attImg?.getAttribute("data-rendered")).toBe("true");
      expect(mdImg?.getAttribute("data-rendered")).toBe("true");
      expect(attVid?.getAttribute("data-rendered")).toBe("true");
    });

    expect(container.querySelector('[data-testid="att-image"] img')?.getAttribute("src")).toBe(
      firstAttImgSrc,
    );
    expect(container.querySelector('[data-testid="md-image"] img')?.getAttribute("src")).toBe(
      firstMdImgSrc,
    );
    expect(container.querySelector('[data-testid="att-video"] video')?.getAttribute("data-uri")).toBe(
      firstVidSrc,
    );
    // Cached files on disk are reused on remount without re-downloading.
    expect(mocks.fetchToSink).toHaveBeenCalledTimes(3);
  });

  it("recovers cleanly when the user leaves mid-download and re-enters before the Pen fetch finishes", async () => {
    const pending = new Map<
      string,
      {
        sinkPath: string;
        resolve: () => void;
      }
    >();
    mocks.fetchToSink.mockImplementation(async (opts: { sinkPath: string; path: string }) => {
      // Simulate native sink creating an empty/partial file immediately before completion.
      mocks.files.set(opts.sinkPath, new Uint8Array(0));
      await new Promise<void>((resolve) => {
        pending.set(opts.path, {
          sinkPath: opts.sinkPath,
          resolve: () => {
            mocks.files.set(opts.sinkPath, new Uint8Array([9, 8, 7, 6]));
            resolve();
          },
        });
      });
      return {
        status: 200,
        headers: {},
        contentType: opts.path.endsWith(".mp4") ? "video/mp4" : "image/png",
        bytesWritten: 4,
      };
    });

    try {
      // 1. Mount and wait for Pen downloads to start (still in flight).
      await act(async () => root.render(<ThreadMediaHarness />));
      await waitForAct(() => expect(pending.size).toBeGreaterThanOrEqual(2));

      // 2. Unmount mid-download (user leaves thread).
      await act(async () => root.render(null));

      // 3. Remount while downloads are still in flight (user re-enters thread).
      await act(async () => root.render(<ThreadMediaHarness />));

      // Must not render broken pen.invalid URLs or 0-byte partial files while still downloading.
      expect(container.querySelector('[data-broken-pen-url="true"]')).toBeNull();

      // 4. Finish the in-flight Pen downloads (and any queued slot after concurrency cap 2).
      await vi.waitFor(async () => {
        await act(async () => {
          for (const [path, entry] of pending) {
            pending.delete(path);
            entry.resolve();
          }
          await Promise.resolve();
        });
        expect(mocks.fetchToSink).toHaveBeenCalledTimes(3);
        expect(pending.size).toBe(0);
      });

      await waitForAct(() => {
        expect(container.querySelector('[data-testid="att-image"] img')?.getAttribute("data-rendered")).toBe("true");
        expect(container.querySelector('[data-testid="md-image"] img')?.getAttribute("data-rendered")).toBe("true");
        expect(container.querySelector('[data-testid="att-video"] video')?.getAttribute("data-rendered")).toBe("true");
      });

      // Every resolved cached file must have non-zero bytes and no duplicate downloads.
      const uris = [
        container.querySelector('[data-testid="att-image"] img')?.getAttribute("src"),
        container.querySelector('[data-testid="md-image"] img')?.getAttribute("src"),
        container.querySelector('[data-testid="att-video"] video')?.getAttribute("data-uri"),
      ];
      for (const uri of uris) {
        expect(uri).toMatch(/^file:\/\/\/cache\/goat-pen-media-cache\//);
        expect(mocks.files.get(uri!)?.byteLength).toBe(4);
      }
      expect(mocks.fetchToSink).toHaveBeenCalledTimes(3);
    } finally {
      for (const [path, entry] of pending) {
        pending.delete(path);
        entry.resolve();
      }
    }
  });

  it("re-downloads when cached media files are purged while backgrounded and remounted", async () => {
    mocks.fetchToSink.mockImplementation(async (opts: { sinkPath: string; path: string }) => {
      mocks.files.set(opts.sinkPath, new Uint8Array([1, 2, 3, 4]));
      return {
        status: 200,
        headers: {},
        contentType: opts.path.endsWith(".mp4") ? "video/mp4" : "image/png",
        bytesWritten: 4,
      };
    });

    await act(async () => root.render(<ThreadMediaHarness />));
    await waitForAct(() => {
      expect(container.querySelector('[data-testid="att-image"] img')?.getAttribute("data-rendered")).toBe("true");
      expect(container.querySelector('[data-testid="md-image"] img')?.getAttribute("data-rendered")).toBe("true");
      expect(container.querySelector('[data-testid="att-video"] video')?.getAttribute("data-rendered")).toBe("true");
    });
    expect(mocks.fetchToSink).toHaveBeenCalledTimes(3);

    // Leave thread + OS purges Paths.cache while backgrounded.
    await act(async () => root.render(null));
    mocks.files.clear();

    // Re-enter thread: must detect purged files and re-download cleanly.
    await act(async () => root.render(<ThreadMediaHarness />));
    await waitForAct(() => {
      expect(container.querySelector('[data-testid="att-image"] img')?.getAttribute("data-rendered")).toBe("true");
      expect(container.querySelector('[data-testid="md-image"] img')?.getAttribute("data-rendered")).toBe("true");
      expect(container.querySelector('[data-testid="att-video"] video')?.getAttribute("data-rendered")).toBe("true");
    });
    expect(mocks.fetchToSink).toHaveBeenCalledTimes(6);
  });

  it("resolves useRefreshAssetUrl to a local file:// URI over Pen instead of http://pen.invalid", async () => {
    mocks.mintRefresh.mockResolvedValue(
      AsyncResult.success({
        relativeUrl: "/api/assets/tok-fresh/clip.mp4",
        expiresAt: Date.now() + 3_600_000,
      }),
    );
    mocks.fetchToSink.mockImplementationOnce(async (opts: { sinkPath: string }) => {
      mocks.files.set(opts.sinkPath, new Uint8Array([1, 2, 3, 4]));
      return { status: 200, headers: {}, contentType: "video/mp4", bytesWritten: 4 };
    });

    let refresh!: () => Promise<string | null>;
    function RefreshHarness() {
      refresh = useRefreshAssetUrl(environmentId, videoAttachmentResource);
      return null;
    }

    await act(async () =>
      root.render(
        <RegistryContext.Provider value={registry}>
          <RefreshHarness />
        </RegistryContext.Provider>,
      ),
    );
    const uri = await refresh();
    expect(uri).toMatch(/^file:\/\/\/cache\/goat-pen-media-cache\/.+\.mp4$/);
    expect(uri).not.toContain("pen.invalid");
  });

  it("auto-refreshes a cached expired Pen asset URL (404 after host restart) and renders the refreshed media", async () => {
    const imgKey = JSON.stringify([environmentId, imageAttachmentResource]);
    let mintGeneration = 0;
    mocks.mintAtomByResource.set(
      imgKey,
      Atom.make(() => {
        mintGeneration += 1;
        return AsyncResult.success({
          relativeUrl:
            mintGeneration === 1
              ? "/api/assets/tok-expired/photo.png"
              : "/api/assets/tok-renewed/photo.png",
          expiresAt: Date.now() + 3_600_000,
        });
      }),
    );

    mocks.fetchToSink.mockImplementation(async (opts: { sinkPath: string; path: string }) => {
      if (opts.path.includes("tok-expired")) {
        return { status: 404, headers: {}, contentType: "application/json", bytesWritten: 0 };
      }
      mocks.files.set(opts.sinkPath, new Uint8Array([1, 2, 3, 4]));
      return {
        status: 200,
        headers: {},
        contentType: opts.path.endsWith(".mp4") ? "video/mp4" : "image/png",
        bytesWritten: 4,
      };
    });

    await act(async () => root.render(<ThreadMediaHarness />));
    await waitForAct(() => {
      expect(container.querySelector('[data-testid="att-image"] img')?.getAttribute("data-rendered")).toBe("true");
      expect(container.querySelector('[data-testid="md-image"] img')?.getAttribute("data-rendered")).toBe("true");
      expect(container.querySelector('[data-testid="att-video"] video')?.getAttribute("data-rendered")).toBe("true");
    });

    const attImgSrc = container.querySelector('[data-testid="att-image"] img')?.getAttribute("src");
    expect(attImgSrc).toMatch(/^file:\/\/\/cache\/goat-pen-media-cache\/.+\.png$/);
    expect(mintGeneration).toBe(2);
  });

  it("keeps direct pen.invalid video URLs loading (not unavailable) while tunneling and reuses cache on remount", async () => {
    let release: (() => void) | undefined;
    mocks.fetchToSink.mockImplementation(async (opts: { sinkPath: string }) => {
      await new Promise<void>((resolve) => {
        release = () => {
          mocks.files.set(opts.sinkPath, new Uint8Array([4, 3, 2, 1]));
          resolve();
        };
      });
      return { status: 200, headers: {}, contentType: "video/mp4", bytesWritten: 4 };
    });

    function DirectVideoHarness() {
      return (
        <RegistryContext.Provider value={registry}>
          <ThreadMediaVisibleContext value={true}>
            <div data-testid="direct-video">
              <ThreadMarkdownVideo
                source={{
                  type: "media",
                  uri: "http://pen.invalid/api/assets/tok-direct/demo.mp4",
                  name: "demo.mp4",
                  mimeType: "video/mp4",
                }}
                environmentId={environmentId}
              />
            </div>
          </ThreadMediaVisibleContext>
        </RegistryContext.Provider>
      );
    }

    try {
      await act(async () => root.render(<DirectVideoHarness />));
      await waitForAct(() => expect(mocks.fetchToSink).toHaveBeenCalledTimes(1));

      // While tunneling over Pen, must not report unavailable or leak pen.invalid.
      const loadingVideo = container.querySelector('[data-testid="direct-video"] video');
      expect(loadingVideo?.getAttribute("data-unavailable")).toBe("false");
      expect(loadingVideo?.getAttribute("data-broken-pen-url")).toBe("false");

      await act(async () => {
        release?.();
        await Promise.resolve();
      });

      await waitForAct(() => {
        expect(
          container.querySelector('[data-testid="direct-video"] video')?.getAttribute("data-rendered"),
        ).toBe("true");
      });
      const cachedUri = container
        .querySelector('[data-testid="direct-video"] video')
        ?.getAttribute("data-uri");
      expect(cachedUri).toMatch(/^file:\/\/\/cache\/goat-pen-media-cache\/.+\.mp4$/);

      // Unmount and remount: immediate cached file:// hit without refetching.
      await act(async () => root.render(null));
      await act(async () => root.render(<DirectVideoHarness />));
      const remountedVideo = container.querySelector('[data-testid="direct-video"] video');
      expect(remountedVideo?.getAttribute("data-rendered")).toBe("true");
      expect(remountedVideo?.getAttribute("data-uri")).toBe(cachedUri);
      expect(mocks.fetchToSink).toHaveBeenCalledTimes(1);
    } finally {
      release?.();
    }
  });

  it("caps automatic Pen re-sign retries to 1 per resource on persistent 404 and resets on explicit Retry", async () => {
    const imgKey = JSON.stringify([environmentId, imageAttachmentResource]);
    let mintGeneration = 0;
    const mintAtom = Atom.make(() => {
      mintGeneration += 1;
      return AsyncResult.success({
        relativeUrl: `/api/assets/tok-persist-${mintGeneration}/photo.png`,
        expiresAt: Date.now() + 3_600_000,
      });
    }).pipe(Atom.keepAlive);
    mocks.mintAtomByResource.set(imgKey, mintAtom);

    // Mirror real useAtomQueryRunner({ refresh: true }): refreshes the shared createUrl atom.
    mocks.mintRefresh.mockImplementation(async () => {
      registry.refresh(mintAtom);
      return registry.get(mintAtom);
    });

    let failMode: "all" | "none" | "tok-4-only" = "all";
    mocks.fetchToSink.mockImplementation(async (opts: { sinkPath: string; path: string }) => {
      await Promise.resolve();
      if (failMode === "all" || (failMode === "tok-4-only" && opts.path.includes("tok-persist-4"))) {
        return { status: 404, headers: {}, contentType: "application/json", bytesWritten: 0 };
      }
      mocks.files.set(opts.sinkPath, new Uint8Array([1, 2, 3, 4]));
      return { status: 200, headers: {}, contentType: "image/png", bytesWritten: 4 };
    });

    function SingleAttachmentImageHarness() {
      return (
        <RegistryContext.Provider value={registry}>
          <div data-testid="single-img">
            <ThreadMarkdownImage
              environmentId={environmentId}
              resource={imageAttachmentResource}
              alt="Photo"
              onPressPreview={() => undefined}
            />
          </div>
        </RegistryContext.Provider>
      );
    }

    await act(async () => root.render(<SingleAttachmentImageHarness />));
    await waitForAct(() => {
      expect(container.textContent).toContain("Image unavailable");
      expect(container.querySelector<HTMLButtonElement>('button[aria-label="Retry image"]')).not.toBeNull();
    });
    // Flush extra async turns so any runaway auto-retry loop would manifest immediately.
    await flushReactMicrotasks(12);

    // Must stop at 2 mints / 2 downloads (initial + 1 automatic re-sign), not loop infinitely.
    expect(mintGeneration).toBe(2);
    expect(mocks.fetchToSink).toHaveBeenCalledTimes(2);
    expect(container.textContent).toContain("Image unavailable");
    const retryButton = container.querySelector<HTMLButtonElement>('button[aria-label="Retry image"]');
    expect(retryButton).not.toBeNull();

    // Explicit user Retry while host still returns 404: performs 1 retry, no runaway loop.
    await act(async () => {
      retryButton!.click();
    });
    await waitForAct(() => {
      expect(mocks.fetchToSink).toHaveBeenCalledTimes(3);
      expect(container.textContent).toContain("Image unavailable");
      expect(container.querySelector<HTMLButtonElement>('button[aria-label="Retry image"]')?.disabled).toBe(
        false,
      );
    });
    await flushReactMicrotasks(12);
    expect(mintGeneration).toBe(3);
    expect(mocks.fetchToSink).toHaveBeenCalledTimes(3);
    expect(container.textContent).toContain("Image unavailable");

    // Host recovers: explicit Retry succeeds and renders the image.
    failMode = "none";
    const retryButton2 = container.querySelector<HTMLButtonElement>('button[aria-label="Retry image"]');
    expect(retryButton2).not.toBeNull();
    await act(async () => {
      retryButton2!.click();
    });
    await waitForAct(() => {
      expect(container.querySelector('[data-testid="single-img"] img')?.getAttribute("data-rendered")).toBe("true");
    });
    expect(mintGeneration).toBe(4);
    expect(mocks.fetchToSink).toHaveBeenCalledTimes(4);

    // Counter was reset on recovery: after cache purge + host restart expiring tok-persist-4,
    // automatic re-sign works once again (tok-persist-4 -> 404 -> tok-persist-5 -> 200).
    await act(async () => root.render(null));
    mocks.files.clear();
    failMode = "tok-4-only";
    await act(async () => root.render(<SingleAttachmentImageHarness />));
    await waitForAct(() => {
      expect(container.querySelector('[data-testid="single-img"] img')?.getAttribute("data-rendered")).toBe("true");
    });
    expect(mintGeneration).toBe(5);
    expect(mocks.fetchToSink).toHaveBeenCalledTimes(6);
  });

  it("blocks Pen workspace-file Retry and refresh when session lacks filesystem:read, and allows once granted", async () => {
    // Current Pen session grants (matches GOAT2_PEN_SESSION_STATE: no filesystem:read).
    mocks.sessionData = {
      authenticated: true,
      ...authScopeResponse([
        AuthOrchestrationReadScope,
        AuthOrchestrationOperateScope,
        AuthDiagnosticsReadScope,
      ]),
    };

    mocks.mintRefresh.mockResolvedValue(
      AsyncResult.success({
        relativeUrl: "/api/assets/tok-ws-retry/diagram.png",
        expiresAt: Date.now() + 3_600_000,
      }),
    );
    mocks.fetchToSink.mockImplementation(async (opts: { sinkPath: string }) => {
      mocks.files.set(opts.sinkPath, new Uint8Array([1, 2, 3, 4]));
      return { status: 200, headers: {}, contentType: "image/png", bytesWritten: 4 };
    });

    let refreshWorkspace!: () => Promise<string | null>;
    let refreshAttachment!: () => Promise<string | null>;
    function ScopeGuardHarness() {
      refreshWorkspace = useRefreshAssetUrl(environmentId, markdownImageResource);
      refreshAttachment = useRefreshAssetUrl(environmentId, imageAttachmentResource);
      return (
        <div data-testid="scoped-md-image">
          <ThreadMarkdownImage
            environmentId={environmentId}
            resource={markdownImageResource}
            alt="Diagram"
            onPressPreview={() => undefined}
          />
        </div>
      );
    }

    await act(async () =>
      root.render(
        <RegistryContext.Provider value={registry}>
          <ScopeGuardHarness />
        </RegistryContext.Provider>,
      ),
    );

    expect(container.textContent).toContain(MISSING_FILE_ACCESS_MESSAGE);
    expect(mocks.fetchToSink).not.toHaveBeenCalled();

    // Tapping Retry on the failed workspace image must not mint or download over Pen.
    const retryButton = container.querySelector<HTMLButtonElement>('button[aria-label="Retry image"]');
    expect(retryButton).not.toBeNull();
    await act(async () => {
      retryButton!.click();
      await Promise.resolve();
    });
    expect(mocks.mintRefresh).not.toHaveBeenCalled();
    expect(mocks.fetchToSink).not.toHaveBeenCalled();
    expect(await refreshWorkspace()).toBeNull();
    expect(mocks.mintRefresh).not.toHaveBeenCalled();
    expect(mocks.fetchToSink).not.toHaveBeenCalled();
    expect(container.querySelector('[data-testid="scoped-md-image"] img')).toBeNull();

    // Attachments remain downloadable even without filesystem:read.
    const attUri = await refreshAttachment();
    expect(attUri).toMatch(/^file:\/\/\/cache\/goat-pen-media-cache\/.+\.png$/);
    expect(mocks.mintRefresh).toHaveBeenCalledTimes(1);
    expect(mocks.fetchToSink).toHaveBeenCalledTimes(1);

    // Once session grants filesystem:read (no hardcoded Pen block), refresh automatically allows it.
    mocks.mintRefresh.mockClear();
    mocks.fetchToSink.mockClear();
    mocks.sessionData = {
      authenticated: true,
      ...authScopeResponse([
        AuthOrchestrationReadScope,
        AuthOrchestrationOperateScope,
        AuthDiagnosticsReadScope,
        AuthFilesystemReadScope,
      ]),
    };
    await act(async () =>
      root.render(
        <RegistryContext.Provider value={registry}>
          <ScopeGuardHarness />
        </RegistryContext.Provider>,
      ),
    );
    const wsUri = await refreshWorkspace();
    expect(wsUri).toMatch(/^file:\/\/\/cache\/goat-pen-media-cache\/.+\.png$/);
    expect(mocks.mintRefresh).toHaveBeenCalledTimes(1);
    expect(mocks.fetchToSink).toHaveBeenCalled();
  });

  it("renders visible images in the thread immediately even while two large Pen video downloads are pending", async () => {
    const videoResource2 = {
      _tag: "attachment" as const,
      attachmentId: "att-vid-2",
      fileName: "clip2.mp4",
      mimeType: "video/mp4",
    };
    mocks.mintByResource.set(JSON.stringify([environmentId, videoResource2]), {
      relativeUrl: "/api/assets/tok-vid-2/clip2.mp4",
      expiresAt: Date.now() + 3_600_000,
    });

    const videoResolvers = new Map<string, () => void>();
    mocks.fetchToSink.mockImplementation(async (opts: { sinkPath: string; path: string }) => {
      if (opts.path.endsWith(".mp4")) {
        await new Promise<void>((resolve) => {
          videoResolvers.set(opts.path, () => {
            mocks.files.set(opts.sinkPath, new Uint8Array([1, 2, 3, 4]));
            resolve();
          });
        });
        return { status: 200, headers: {}, contentType: "video/mp4", bytesWritten: 4 };
      }
      mocks.files.set(opts.sinkPath, new Uint8Array([9, 8, 7, 6]));
      return { status: 200, headers: {}, contentType: "image/png", bytesWritten: 4 };
    });

    function VideosBeforeImageHarness() {
      return (
        <RegistryContext.Provider value={registry}>
          <ThreadMediaVisibleContext value={true}>
            <div>
              <div data-testid="vid-1">
                <ThreadMarkdownVideo
                  source={{
                    type: "media",
                    name: "clip.mp4",
                    mimeType: "video/mp4",
                    environmentId,
                    resource: videoAttachmentResource,
                  }}
                  environmentId={environmentId}
                />
              </div>
              <div data-testid="vid-2">
                <ThreadMarkdownVideo
                  source={{
                    type: "media",
                    name: "clip2.mp4",
                    mimeType: "video/mp4",
                    environmentId,
                    resource: videoResource2,
                  }}
                  environmentId={environmentId}
                />
              </div>
              <div data-testid="fast-image">
                <ThreadMarkdownImage
                  environmentId={environmentId}
                  resource={markdownImageResource}
                  alt="Fast Image"
                  onPressPreview={() => undefined}
                />
              </div>
            </div>
          </ThreadMediaVisibleContext>
        </RegistryContext.Provider>
      );
    }

    try {
      await act(async () => root.render(<VideosBeforeImageHarness />));

      // Image MUST render immediately while both videos are still unresolved.
      await waitForAct(() => {
        expect(
          container.querySelector('[data-testid="fast-image"] img')?.getAttribute("data-rendered"),
        ).toBe("true");
      });
      expect(videoResolvers.size).toBe(1);
    } finally {
      await vi.waitFor(async () => {
        await act(async () => {
          for (const resolve of videoResolvers.values()) resolve();
          await Promise.resolve();
        });
        expect(
          container.querySelector('[data-testid="vid-2"] video')?.getAttribute("data-rendered"),
        ).toBe("true");
      });
    }
  });

  it("streams Pen videos immediately via the loopback Range proxy URL when native proxy is available without full fetchToSink download", async () => {
    mocks.isMediaProxyAvailable.mockReturnValue(true);
    mocks.registerMediaProxyRoute.mockResolvedValueOnce(
      "http://127.0.0.1:51234/m/cap-secret/route-vid-1/clip.mp4",
    );

    function StreamingVideoHarness() {
      return (
        <RegistryContext.Provider value={registry}>
          <ThreadMediaVisibleContext value={true}>
            <div data-testid="streaming-video">
              <ThreadMarkdownVideo
                source={{
                  type: "media",
                  name: "clip.mp4",
                  mimeType: "video/mp4",
                  environmentId,
                  resource: videoAttachmentResource,
                }}
                environmentId={environmentId}
              />
            </div>
          </ThreadMediaVisibleContext>
        </RegistryContext.Provider>
      );
    }

    await act(async () => root.render(<StreamingVideoHarness />));
    await waitForAct(() => {
      const video = container.querySelector('[data-testid="streaming-video"] video');
      expect(video?.getAttribute("data-rendered")).toBe("true");
      expect(video?.getAttribute("data-uri")).toBe(
        "http://127.0.0.1:51234/m/cap-secret/route-vid-1/clip.mp4",
      );
    });
    expect(mocks.fetchToSink).not.toHaveBeenCalled();

    // Unmount and remount: renders immediately from the registered proxy URL without re-registering.
    await act(async () => root.render(null));
    await act(async () => root.render(<StreamingVideoHarness />));
    const remounted = container.querySelector('[data-testid="streaming-video"] video');
    expect(remounted?.getAttribute("data-rendered")).toBe("true");
    expect(remounted?.getAttribute("data-uri")).toBe(
      "http://127.0.0.1:51234/m/cap-secret/route-vid-1/clip.mp4",
    );
    expect(mocks.registerMediaProxyRoute).toHaveBeenCalledTimes(1);
    expect(mocks.fetchToSink).not.toHaveBeenCalled();
  });
});
