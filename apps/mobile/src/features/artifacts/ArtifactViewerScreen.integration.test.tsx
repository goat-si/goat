// @vitest-environment jsdom
import { EnvironmentId } from "@goat2/contracts";
import { AsyncResult } from "effect/reactivity";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  goBack: vi.fn(),
  navigate: vi.fn(),
  list: vi.fn(),
  get: vi.fn(),
  read: vi.fn(),
  pin: vi.fn(),
  rename: vi.fn(),
  star: vi.fn(),
  delete: vi.fn(),
  restore: vi.fn(),
  cmds: {
    list: Symbol("list"),
    get: Symbol("get"),
    read: Symbol("read"),
    pin: Symbol("pin"),
    rename: Symbol("rename"),
    star: Symbol("star"),
    delete: Symbol("delete"),
    restore: Symbol("restore"),
  },
  kv: new Map<string, string>(),
}));

vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({ goBack: mocks.goBack, navigate: mocks.navigate }),
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }),
}));
vi.mock("react-native", () => ({
  Share: { share: vi.fn() },
  ScrollView: (props: { children?: ReactNode; testID?: string }) => <div data-testid={props.testID}>{props.children}</div>,
  View: (props: { children?: ReactNode; testID?: string; accessibilityLabel?: string }) => (
    <div data-testid={props.testID} aria-label={props.accessibilityLabel}>{props.children}</div>
  ),
  Pressable: (props: { children?: ReactNode; testID?: string; accessibilityLabel?: string; disabled?: boolean; onPress?: () => void }) => (
    <button type="button" data-testid={props.testID} aria-label={props.accessibilityLabel} disabled={props.disabled} onClick={props.onPress}>
      {props.children}
    </button>
  ),
}));
vi.mock("expo-clipboard", () => ({ setStringAsync: vi.fn() }));
vi.mock("expo-crypto", () => ({ randomUUID: () => "share-id" }));
vi.mock("expo-sharing", () => ({ shareAsync: vi.fn(), isAvailableAsync: () => Promise.resolve(true) }));
vi.mock("expo-file-system", () => ({ Paths: { cache: "cache" }, File: class { uri = "file://artifact"; write() {} delete() {} } }));
vi.mock("../../state/workspace", () => ({
  useWorkspaceState: () => ({ environments: [{ environmentId: "env-mac", connectionState: "connected" }] }),
}));
vi.mock("../../native/NativeScrollViewMarker", () => ({
  NativeScrollView: (props: {
    children?: ReactNode;
    testID?: string;
    contentInsetAdjustmentBehavior?: string;
  }) => (
    <div
      data-testid={props.testID}
      data-native-scroll="true"
      data-inset-behavior={props.contentInsetAdjustmentBehavior}
    >
      {props.children}
    </div>
  ),
}));
vi.mock("../../components/ui/AppBar", () => ({
  AppBar: (props: { title: string; onBack?: () => void }) => (
    <header data-testid="native-app-bar" data-title={props.title}>
      {props.onBack ? <button type="button" aria-label="Back" onClick={props.onBack}>Back</button> : null}
    </header>
  ),
}));
vi.mock("../../components/ui/AppActivityIndicator", () => ({ AppActivityIndicator: () => <span /> }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: (props: { name: string }) => <span data-symbol={props.name} /> }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode; testID?: string }) => <span data-testid={props.testID}>{props.children}</span>,
  AppTextInput: (props: { testID?: string; value?: string; onChangeText?: (value: string) => void }) => (
    <input data-testid={props.testID} value={props.value} onChange={(e) => props.onChangeText?.(e.target.value)} />
  ),
}));
vi.mock("../../components/ui/Sheet", () => ({ Sheet: (props: { children?: ReactNode }) => <div>{props.children}</div> }));
vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (source: string, vars?: Record<string, unknown>) =>
    vars ? source.replace(/\{([a-zA-Z0-9_]+)\}/g, (m, k: string) => (vars[k] === undefined ? m : String(vars[k]))) : source,
}));
vi.mock("@goat2/client-runtime/state/runtime", () => ({
  createEnvironmentCommand: (_runtime: unknown, spec: unknown) => spec,
}));
vi.mock("../../connection/runtime", () => ({ connectionAtomRuntime: {} }));
vi.mock("../../persistence/hot-shell-store", () => ({
  defaultHotShellKvStore: {
    getStringSync: (k: string) => mocks.kv.get(k) ?? null,
    setStringSync: (k: string, v: string) => void mocks.kv.set(k, v),
    deleteKeySync: (k: string) => void mocks.kv.delete(k),
    clearAllSync: () => mocks.kv.clear(),
  },
}));
vi.mock("./useArtifactCache", async () => {
  const { createArtifactCache } = await import("./artifactsCache");
  const { defaultHotShellKvStore } = await import("../../persistence/hot-shell-store");
  const { useState } = await import("react");
  return { useArtifactCache: () => useState(() => createArtifactCache(defaultHotShellKvStore, "env-mac"))[0] };
});
vi.mock("./artifactsClient", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./artifactsClient")>();
  return {
    ...actual,
    listArtifactsCommand: mocks.cmds.list,
    getArtifactCommand: mocks.cmds.get,
    readArtifactTextCommand: mocks.cmds.read,
    setArtifactPinnedCommand: mocks.cmds.pin,
    renameArtifactCommand: mocks.cmds.rename,
    setArtifactStarredCommand: mocks.cmds.star,
    deleteArtifactCommand: mocks.cmds.delete,
    restoreArtifactCommand: mocks.cmds.restore,
  };
});
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: (cmd: symbol) =>
    cmd === mocks.cmds.list ? mocks.list
    : cmd === mocks.cmds.get ? mocks.get
    : cmd === mocks.cmds.read ? mocks.read
    : cmd === mocks.cmds.pin ? mocks.pin
    : cmd === mocks.cmds.rename ? mocks.rename
    : cmd === mocks.cmds.star ? mocks.star
    : cmd === mocks.cmds.delete ? mocks.delete
    : mocks.restore,
}));
vi.mock("../goat-bot/GoatBotMarkdown", () => ({
  GoatBotMarkdown: (props: { text: string }) => <p data-testid="artifact-markdown">{props.text}</p>,
}));
vi.mock("../threads/LiveVisualWebView", () => ({ LiveVisualWebView: () => <iframe /> }));
vi.mock("../threads/NativeChartCard", () => ({ NativeChartCard: () => <div /> }));

import { defaultHotShellKvStore } from "../../persistence/hot-shell-store";
import { createArtifactCache } from "./artifactsCache";
import { ArtifactViewerScreen } from "./ArtifactViewerScreen";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const CACHED_RECORD = {
  artifactId: "art_a",
  title: "Launch plan",
  kind: "markdown",
  latestVersion: 1,
  latestVersionId: "artv_1",
  updatedAtMs: 10,
  createdAtMs: 1,
};

const VERSION_ROW = {
  artifactId: "art_a",
  version: 1,
  versionId: "artv_1",
  contentSha256: "sha1",
  sizeBytes: 20,
  rawBytes: 20,
  change: "create" as const,
  createdAtMs: 1,
  pinned: false,
};

describe("ArtifactViewerScreen + ArtifactsBrowser integration", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.kv.clear();
  });

  it("refreshes a cached artifact once without looping when responses return fresh cloned objects and updates the native AppBar title", async () => {
    const cache = createArtifactCache(defaultHotShellKvStore, EnvironmentId.make("env-mac"));
    cache.writeDetail({ artifact: { ...CACHED_RECORD }, versions: [{ ...VERSION_ROW }] }, 1);

    mocks.get.mockImplementation(async () =>
      AsyncResult.success({
        artifact: { ...CACHED_RECORD, title: "Updated launch plan", updatedAtMs: 20 },
        versions: [{ ...VERSION_ROW }],
      }),
    );
    mocks.read.mockImplementation(async () =>
      AsyncResult.success({
        artifactId: "art_a",
        version: 1,
        text: "# Updated launch plan\n\nBody text",
        truncated: false,
      }),
    );

    const host = document.createElement("div");
    const root = createRoot(host);
    await act(async () => {
      root.render(
        <ArtifactViewerScreen
          route={{ params: { environmentId: "env-mac", machineLabel: "Mac", artifactId: "art_a" } }}
        />,
      );
    });
    // Flush extra microtasks to ensure no follow-up refresh loop occurs.
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(mocks.get).toHaveBeenCalledTimes(1);
    expect(mocks.read).toHaveBeenCalledTimes(1);
    expect(host.querySelector('[data-testid="native-app-bar"]')?.getAttribute("data-title")).toBe("Updated launch plan");
    const viewerScroll = host.querySelector('[data-testid="artifact-viewer-scroll"]');
    expect(viewerScroll?.getAttribute("data-native-scroll")).toBe("true");
    expect(viewerScroll?.getAttribute("data-inset-behavior")).toBe("automatic");
    expect(host.querySelector('[data-testid="artifact-markdown"]')?.textContent).toContain("Body text");
    expect(host.textContent).not.toContain("Back to artifacts");

    act(() => root.unmount());
  });
});
