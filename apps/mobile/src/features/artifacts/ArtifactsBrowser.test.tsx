// @vitest-environment jsdom
import { EnvironmentId } from "@goat2/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  list: vi.fn(),
  get: vi.fn(),
  read: vi.fn(),
  pin: vi.fn(),
  rename: vi.fn(), star: vi.fn(), delete: vi.fn(), restore: vi.fn(),
  share: vi.fn(), copy: vi.fn(), shareFile: vi.fn(), fileWrite: vi.fn(),
  cmds: { list: Symbol("list"), get: Symbol("get"), read: Symbol("read"), pin: Symbol("pin"), rename: Symbol("rename"), star: Symbol("star"), delete: Symbol("delete"), restore: Symbol("restore") },
  kv: new Map<string, string>(),
}));

vi.mock("react-native", () => ({
  Share: { share: mocks.share },
  ScrollView: (props: { children?: ReactNode; testID?: string }) => (
    <div data-testid={props.testID}>{props.children}</div>
  ),
  View: (props: { children?: ReactNode; testID?: string; accessibilityLabel?: string }) => (
    <div data-testid={props.testID} aria-label={props.accessibilityLabel}>
      {props.children}
    </div>
  ),
  Pressable: (props: {
    children?: ReactNode;
    testID?: string;
    accessibilityLabel?: string;
    disabled?: boolean;
    onPress?: () => void;
  }) => (
    <button
      type="button"
      data-testid={props.testID}
      aria-label={props.accessibilityLabel}
      disabled={props.disabled}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
}));
vi.mock("expo-clipboard", () => ({ setStringAsync: mocks.copy }));
vi.mock("expo-crypto", () => ({ randomUUID: () => "share-id" }));
vi.mock("expo-sharing", () => ({ shareAsync: mocks.shareFile, isAvailableAsync: () => Promise.resolve(true) }));
vi.mock("expo-file-system", () => ({ Paths: { cache: "cache" }, File: class { uri = "file://artifact"; write = mocks.fileWrite; delete() {} } }));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 0, left: 0 }),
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
vi.mock("../../components/ui/AppActivityIndicator", () => ({ AppActivityIndicator: () => <span /> }));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <span data-symbol={props.name} />,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode; testID?: string }) => <span data-testid={props.testID}>{props.children}</span>,
  AppTextInput: (props: { testID?: string; value?: string; onChangeText?: (value: string) => void }) => <input data-testid={props.testID} value={props.value} onChange={(e) => props.onChangeText?.(e.target.value)} />,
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
    cmd === mocks.cmds.list ? mocks.list : cmd === mocks.cmds.get ? mocks.get : cmd === mocks.cmds.read ? mocks.read : cmd === mocks.cmds.pin ? mocks.pin : cmd === mocks.cmds.rename ? mocks.rename : cmd === mocks.cmds.star ? mocks.star : cmd === mocks.cmds.delete ? mocks.delete : mocks.restore,
}));
vi.mock("../goat-bot/GoatBotMarkdown", () => ({
  GoatBotMarkdown: (props: { text: string }) => <p data-testid="artifact-markdown">{props.text}</p>,
}));
vi.mock("../threads/LiveVisualWebView", () => ({
  LiveVisualWebView: (props: { html: string }) => <iframe data-testid="artifact-sandbox" title={props.html} />,
}));
vi.mock("../threads/NativeChartCard", () => ({ NativeChartCard: () => <div data-testid="artifact-chart" /> }));

import { installDisplayStore } from "../../persistence/pairedDisplayCache";
import { defaultHotShellKvStore } from "../../persistence/hot-shell-store";
import { ArtifactsBrowser } from "./ArtifactsBrowser";
import { getArtifactNotice, setArtifactNotice } from "./artifactNoticeStore";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const ENV = EnvironmentId.make("env-mac");
const A = {
  artifactId: "art_a",
  title: "Launch plan",
  kind: "markdown",
  latestVersion: 2,
  latestVersionId: "artv_2",
  updatedAtMs: 20,
  createdAtMs: 1,
};
const B = { ...A, artifactId: "art_b", title: "Board", kind: "html", latestVersion: 1, latestVersionId: "artv_b1", updatedAtMs: 10 };
const v = (n: number, pinned = false, id = "art_a") => ({
  artifactId: id,
  version: n,
  versionId: "artv_" + n,
  contentSha256: "sha" + n,
  rawBytes: 3,
  pinned,
  change: "patch",
  createdAtMs: n,
});

async function render(connected: boolean, searchQuery = "") {
  const host = document.createElement("div");
  const root = createRoot(host);
  await act(async () => {
    root.render(
      <ArtifactsBrowser environmentId={ENV} machineLabel="Mac Studio" connected={connected} searchQuery={searchQuery} onSelectThread={() => undefined} />,
    );
  });
  return { host, unmount: () => act(() => root.unmount()) };
}

const q = (host: HTMLElement, id: string) => host.querySelector(`[data-testid="${id}"]`);

async function click(el: Element | null) {
  if (!el) throw new Error("missing element");
  await act(async () => {
    (el as HTMLElement).click();
  });
}

describe("ArtifactsBrowser", () => {
  beforeEach(() => {
    mocks.kv.clear();
    installDisplayStore({ kv: defaultHotShellKvStore, now: Date.now, scopes: async () => ["pair"],
      seal: async (value) => value, open: async (value) => value });
    setArtifactNotice(null);
    for (const fn of [mocks.list, mocks.get, mocks.read, mocks.pin, mocks.rename, mocks.star, mocks.delete, mocks.restore]) fn.mockReset();
  });

  it("shows cached records before the connected read settles and reconciles a live empty list", async () => {
    mocks.list.mockResolvedValueOnce(AsyncResult.success({ records: [A], complete: true }));
    const first = await render(true);
    await first.unmount();
    installDisplayStore({ kv: defaultHotShellKvStore, now: Date.now, scopes: async () => ["pair"],
      seal: async (value) => value, open: async (value) => value });
    const next = Promise.withResolvers<unknown>();
    mocks.list.mockReturnValueOnce(next.promise);
    const { host, unmount } = await render(true);
    expect(host.textContent).toContain(A.title);
    expect(host.textContent).toContain("Cached copy");
    await act(async () => next.resolve(AsyncResult.success({ records: [], complete: true })));
    expect(host.textContent).not.toContain(A.title);
    await unmount();
  });

  it("purges an earlier list on a denied refresh, including after a cold offline mount", async () => {
    mocks.list.mockResolvedValueOnce(AsyncResult.success({ records: [A], complete: true }));
    const first = await render(true);
    await first.unmount();
    mocks.list.mockResolvedValueOnce(AsyncResult.failure(Cause.fail({ _tag: "EnvironmentAuthorizationError" })));
    const denied = await render(true);
    expect(denied.host.textContent).not.toContain(A.title);
    await denied.unmount();
    const offline = await render(false);
    expect(offline.host.textContent).not.toContain(A.title);
    await offline.unmount();
  });

  it("opens immutable cached text while the connected detail and text requests are pending", async () => {
    const detail = { artifact: A, versions: [v(2)] };
    mocks.get.mockResolvedValueOnce(AsyncResult.success(detail));
    mocks.read.mockResolvedValueOnce(AsyncResult.success({ text: "Cached body" }));
    const draw = async () => {
      const host = document.createElement("div");
      const root = createRoot(host);
      await act(async () => root.render(<ArtifactsBrowser environmentId={ENV} machineLabel="Computer"
        connected searchQuery="" initialArtifact={A} onSelectThread={() => {}} />));
      return { host, root };
    };
    const first = await draw();
    act(() => first.root.unmount());
    const get = Promise.withResolvers<unknown>();
    const read = Promise.withResolvers<unknown>();
    mocks.get.mockReturnValueOnce(get.promise);
    mocks.read.mockReturnValueOnce(read.promise);
    const second = await draw();
    expect(second.host.textContent).toContain("Cached body");
    await act(async () => get.resolve(AsyncResult.success(detail)));
    expect(second.host.textContent).toContain("Cached body");
    await act(async () => read.resolve(AsyncResult.failure(Cause.fail({ _tag: "EnvironmentAuthorizationError" }))));
    expect(second.host.textContent).not.toContain("Cached body");
    act(() => second.root.unmount());
  });

  it("cannot restore an artifact from a late mutation after the same computer changes owners", async () => {
    const { clearDisplayData } = await import("../../persistence/pairedDisplayCache");
    const detail = { artifact: A, versions: [v(2)] };
    mocks.list.mockResolvedValueOnce(AsyncResult.success({ records: [A], complete: true }))
      .mockResolvedValue(AsyncResult.success({ records: [], complete: true }));
    mocks.get.mockResolvedValue(AsyncResult.success(detail));
    mocks.read.mockResolvedValue(AsyncResult.success({ text: "Private" }));
    const pending = Promise.withResolvers<unknown>();
    mocks.star.mockReturnValueOnce(pending.promise);
    const { host, unmount } = await render(true);
    await click(q(host, "artifact-row-art_a"));
    await click(q(host, "artifact-more"));
    await click(q(host, "artifact-star"));
    await act(async () => clearDisplayData(ENV));
    await act(async () => pending.resolve(AsyncResult.success(detail)));
    expect(host.textContent).not.toContain("Private");
    await unmount();
    const { openArtifactCache } = await import("./useArtifactCache");
    expect((await openArtifactCache(ENV)).readDetail(A.artifactId)).toBeNull();
  });

  it("invalidates every artifact writer when one open route is denied", async () => {
    const { openArtifactCache } = await import("./useArtifactCache");
    const library = await openArtifactCache(ENV);
    const viewer = await openArtifactCache(ENV);
    viewer.clear();
    library.writeList([A], Date.now());
    await act(async () => {});
    expect((await openArtifactCache(ENV)).readList()).toBeNull();
  });

  it("does not erase the fleet or PRs when only an artifact read was refused", async () => {
    const { displayStore } = await import("../../persistence/pairedDisplayCache");
    await displayStore!.write(ENV, "fleet", "peer");
    const pr = await displayStore!.pack(ENV, "pr", "list");
    mocks.list.mockResolvedValue(AsyncResult.failure(Cause.fail({ code: "permission_denied" })));
    const { unmount } = await render(true);
    expect(await displayStore!.read(ENV, "fleet")).toBe("peer");
    expect(await displayStore!.unpack(ENV, "pr", pr!)).toBe("list");
    await unmount();
  });

  it("removes the whole open copy when a mutation reports permission loss", async () => {
    mocks.list.mockResolvedValue(AsyncResult.success({ records: [A], complete: true }));
    mocks.get.mockResolvedValue(AsyncResult.success({ artifact: A, versions: [v(2)] }));
    mocks.read.mockResolvedValue(AsyncResult.success({ text: "Restricted" }));
    mocks.star.mockResolvedValue(AsyncResult.failure(Cause.fail({ code: "permission_denied" })));
    const { host, unmount } = await render(true);
    await click(q(host, "artifact-row-art_a"));
    await click(q(host, "artifact-more"));
    await click(q(host, "artifact-star"));
    expect(host.textContent).not.toContain("Restricted");
    await unmount();
    const next = await render(false);
    expect(next.host.textContent).not.toContain(A.title);
    await next.unmount();
  });

  it("keeps a chosen older version on screen during reconnect", async () => {
    mocks.get.mockResolvedValue(AsyncResult.success({ artifact: A, versions: [v(2), v(1)] }));
    mocks.read.mockImplementation(async ({ input }) => AsyncResult.success({ text: "text v" + input.version }));
    const host = document.createElement("div");
    const root = createRoot(host);
    const show = (connected: boolean) => act(async () => root.render(
      <ArtifactsBrowser environmentId={ENV} machineLabel="Computer" connected={connected}
        searchQuery="" initialArtifact={A} onSelectThread={() => {}} />,
    ));
    await show(true);
    await click(q(host, "artifact-version-1"));
    expect(host.textContent).toContain("text v1");
    await show(false);
    expect(host.textContent).toContain("text v1");
    await show(true);
    expect(host.textContent).toContain("text v1");
    act(() => root.unmount());
  });

  it("does not overwrite the viewer index when Library refreshes on return", async () => {
    const { openArtifactCache } = await import("./useArtifactCache");
    const library = await openArtifactCache(ENV);
    const viewer = await openArtifactCache(ENV);
    viewer.writeDetail({ artifact: A, versions: [v(2)] }, Date.now());
    viewer.writeText(A.artifactId, "artv_2", "sha2", "Saved", Date.now());
    await act(async () => {});
    library.writeList([A], Date.now(), { complete: true });
    await act(async () => {});
    // A new store has no shared in-memory index from the previous application.
    installDisplayStore({ kv: defaultHotShellKvStore, now: Date.now, scopes: async () => ["pair"],
      seal: async (value) => value, open: async (value) => value });
    const cold = await openArtifactCache(ENV);
    expect(cold.readDetail(A.artifactId)?.value.artifact).toEqual(A);
    await cold.warmText?.(A.artifactId, "artv_2", "sha2");
    expect(cold.readText(A.artifactId, "artv_2", "sha2")?.value).toBe("Saved");
  });

  it.each(["get", "read"] as const)("evicts a deleted copy when %s returns not_found", async (method) => {
    mocks.list.mockResolvedValue(AsyncResult.success({ records: [A], complete: true }));
    mocks.get.mockResolvedValue(AsyncResult.success({ artifact: A, versions: [v(2)] }));
    mocks.read.mockResolvedValue(AsyncResult.success({ text: "Removed" }));
    const first = await render(true);
    await click(q(first.host, "artifact-row-art_a"));
    await first.unmount();
    mocks[method].mockResolvedValueOnce(AsyncResult.failure(Cause.fail({ code: "not_found" })));
    const second = await render(true);
    await click(q(second.host, "artifact-row-art_a"));
    expect(second.host.textContent).not.toContain("Removed");
    await second.unmount();
    const offline = await render(false);
    expect(offline.host.textContent).not.toContain(A.title);
    await offline.unmount();
  });

  it("validates a rename, toggles the star and confirms deletion", async () => {
    mocks.list.mockResolvedValue(AsyncResult.success({ records: [A], complete: true }));
    mocks.get.mockResolvedValue(AsyncResult.success({ artifact: A, versions: [v(2), v(1)] }));
    mocks.read.mockResolvedValue(AsyncResult.success({ artifact: A, version: v(2), text: "t" }));
    mocks.star.mockResolvedValue(AsyncResult.success({ artifact: { ...A, starred: true }, versions: [v(2), v(1)] }));
    mocks.delete.mockResolvedValue(AsyncResult.success({ artifact: A, replayed: false }));
    const { host, unmount } = await render(true);
    await click(q(host, "artifact-row-art_a"));
    await click(q(host, "artifact-more"));
    await click(q(host, "artifact-rename"));
    const input = q(host, "artifact-rename-input") as HTMLInputElement;
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    await act(async () => { setter.call(input, " "); input.dispatchEvent(new Event("input", { bubbles: true })); });
    await click(q(host, "artifact-rename-save"));
    expect(mocks.rename).not.toHaveBeenCalled();
    expect(q(host, "artifact-rename-error")).not.toBeNull();
    await click(q(host, "artifact-rename-cancel"));
    await click(q(host, "artifact-star"));
    expect(mocks.star).toHaveBeenCalledWith({ environmentId: ENV, input: { artifactId: "art_a", starred: true } });
    await click(q(host, "artifact-delete"));
    expect(q(host, "artifact-delete-confirm")?.textContent).toContain("Launch plan");
    expect(q(host, "artifact-delete-confirm")?.textContent).toContain("2");
    expect(mocks.delete).not.toHaveBeenCalled();
    await click(q(host, "artifact-delete-confirm-button"));
    expect(mocks.delete).toHaveBeenCalledWith({ environmentId: ENV, input: { artifactId: "art_a", expectedVersion: 2 } });
    expect(q(host, "artifact-row-art_a")).toBeNull();
    expect(getArtifactNotice()).toBe("Artifact deleted");
    unmount();
  });

  it("offers a calm retry when restore conflicts", async () => {
    mocks.list.mockResolvedValue(AsyncResult.success({ records: [A], complete: true }));
    mocks.get.mockResolvedValue(AsyncResult.success({ artifact: A, versions: [v(2), v(1)] }));
    mocks.read.mockResolvedValue(AsyncResult.success({ artifact: A, version: v(2), text: "t" }));
    mocks.restore.mockResolvedValue(AsyncResult.failure(Cause.fail({ reason: "version_conflict" })));
    const { host, unmount } = await render(true);
    await click(q(host, "artifact-row-art_a"));
    await click(q(host, "artifact-versions-button"));
    await click(q(host, "artifact-restore-1"));
    expect(mocks.restore).toHaveBeenCalledWith({ environmentId: ENV, input: { artifactId: "art_a", version: 1, expectedVersion: 2 } });
    expect(q(host, "artifact-restore-error")?.textContent).toContain("changed");
    unmount();
  });

  it("saves a trimmed title and opens the new version after restoring", async () => {
    const renamed = { ...A, title: "New title" };
    const restored = { ...renamed, latestVersion: 3, latestVersionId: "artv_3" };
    mocks.list.mockResolvedValue(AsyncResult.success({ records: [A], complete: true }));
    mocks.get.mockResolvedValueOnce(AsyncResult.success({ artifact: A, versions: [v(2), v(1)] }))
      .mockResolvedValueOnce(AsyncResult.success({ artifact: restored, versions: [v(3), v(2), v(1)] }));
    mocks.read.mockImplementation(async ({ input }: { input: { version: number } }) => AsyncResult.success({ artifact: restored, version: v(input.version), text: "v" + input.version }));
    mocks.rename.mockResolvedValue(AsyncResult.success({ artifact: renamed, versions: [v(2), v(1)] }));
    mocks.restore.mockResolvedValue(AsyncResult.success({ artifact: restored, version: v(3), replayed: false }));
    const { host, unmount } = await render(true);
    await click(q(host, "artifact-row-art_a")); await click(q(host, "artifact-more")); await click(q(host, "artifact-rename"));
    const input = q(host, "artifact-rename-input") as HTMLInputElement;
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    await act(async () => { setter.call(input, "  New title  "); input.dispatchEvent(new Event("input", { bubbles: true })); });
    await click(q(host, "artifact-rename-save"));
    expect(mocks.rename).toHaveBeenCalledWith({ environmentId: ENV, input: { artifactId: "art_a", title: "New title" } });
    await click(q(host, "artifact-versions-button")); await click(q(host, "artifact-restore-1"));
    expect(q(host, "artifact-markdown")?.textContent).toBe("v3");
    expect(mocks.restore).toHaveBeenCalledWith({ environmentId: ENV, input: { artifactId: "art_a", version: 1, expectedVersion: 2 } });
    unmount();
  });

  it("does not navigate again when deletion finishes after the user already went back", async () => {
    mocks.get.mockResolvedValue(AsyncResult.success({ artifact: A, versions: [v(2)] }));
    mocks.read.mockResolvedValue(AsyncResult.success({ artifact: A, version: v(2), text: "t" }));
    let finish: (value: unknown) => void = () => undefined;
    mocks.delete.mockImplementation(() => new Promise((resolve) => { finish = resolve; }));
    const host = document.createElement("div"); const root = createRoot(host); const onBack = vi.fn();
    await act(async () => root.render(<ArtifactsBrowser environmentId={ENV} machineLabel="Mac Studio" connected searchQuery="" onSelectThread={() => undefined} initialArtifact={A} onBack={onBack} />));
    await click(q(host, "artifact-more")); await click(q(host, "artifact-delete")); await click(q(host, "artifact-delete-confirm-button"));
    await click(host.querySelector('[aria-label="Back to artifacts"]'));
    expect(onBack).toHaveBeenCalledOnce();
    await act(async () => { finish(AsyncResult.success({ artifact: A, replayed: false })); });
    expect(onBack).toHaveBeenCalledOnce();
    act(() => root.unmount());
  });

  it("switches between preview and source and shares or copies the text", async () => {
    mocks.list.mockResolvedValue(AsyncResult.success({ records: [A], complete: true }));
    mocks.get.mockResolvedValue(AsyncResult.success({ artifact: A, versions: [v(2)] }));
    mocks.read.mockResolvedValue(AsyncResult.success({ artifact: A, version: v(2), text: "# source" }));
    mocks.share.mockResolvedValue({}); mocks.copy.mockResolvedValue(true); mocks.shareFile.mockResolvedValue(undefined);
    const { host, unmount } = await render(true);
    await click(q(host, "artifact-row-art_a"));
    expect(q(host, "artifact-markdown")).not.toBeNull();
    await click(q(host, "artifact-source-toggle"));
    expect(q(host, "artifact-source-text")?.textContent).toBe("# source");
    await click(q(host, "artifact-share"));
    await click(q(host, "artifact-share-text"));
    expect(mocks.share).toHaveBeenCalledWith({ message: "# source" });
    await click(q(host, "artifact-copy"));
    expect(mocks.copy).toHaveBeenCalledWith("# source");
    await click(q(host, "artifact-save-file"));
    // expo-sharing loads on first use (lazyNativeModules.ts), so the save runs after that load.
    await vi.waitFor(() => {
      expect(mocks.fileWrite).toHaveBeenCalledWith("# source");
      expect(mocks.shareFile).toHaveBeenCalled();
    });
    unmount();
  });

  it("combines kind selection with the library search", async () => {
    mocks.list.mockResolvedValue(AsyncResult.success({ records: [A, B], complete: true }));
    const { host, unmount } = await render(true, "board");
    expect(q(host, "artifact-row-art_b")).not.toBeNull();
    await click(q(host, "artifact-filter-markdown"));
    expect(q(host, "artifact-row-art_b")).toBeNull();
    await click(q(host, "artifact-filter-html"));
    expect(q(host, "artifact-row-art_b")).not.toBeNull();
    expect(q(host, "artifact-row-art_a")).toBeNull();
    unmount();
  });

  it("opens a selected artifact through the enclosing navigation", async () => {
    mocks.list.mockResolvedValue(AsyncResult.success({ records: [A], complete: true }));
    const onOpenArtifact = vi.fn();
    const host = document.createElement("div");
    const root = createRoot(host);
    await act(async () => root.render(
      <ArtifactsBrowser environmentId={ENV} machineLabel="Mac Studio" connected searchQuery="" onSelectThread={() => undefined} onOpenArtifact={onOpenArtifact} />,
    ));
    await click(q(host, "artifact-row-art_a"));
    expect(onOpenArtifact).toHaveBeenCalledWith(A);
    expect(q(host, "artifact-viewer")).toBeNull();
    act(() => root.unmount());
  });

  it("refreshes the list after returning from the viewer", async () => {
    mocks.list.mockResolvedValueOnce(AsyncResult.success({ records: [A], complete: true }))
      .mockResolvedValueOnce(AsyncResult.success({ records: [], complete: true }));
    const host = document.createElement("div");
    const root = createRoot(host);
    const renderAt = (refreshKey: number) => <ArtifactsBrowser environmentId={ENV} machineLabel="Mac Studio" connected searchQuery="" refreshKey={refreshKey} onSelectThread={() => undefined} />;
    await act(async () => root.render(renderAt(0)));
    expect(q(host, "artifact-row-art_a")).not.toBeNull();
    await act(async () => root.render(renderAt(1)));
    expect(q(host, "artifact-row-art_a")).toBeNull();
    act(() => root.unmount());
  });

  it("shows starred rows and opens their actions", async () => {
    const starred = { ...A, starred: true };
    mocks.list.mockResolvedValue(AsyncResult.success({ records: [starred], complete: true }));
    const onOpenActions = vi.fn();
    const host = document.createElement("div"); const root = createRoot(host);
    await act(async () => root.render(<ArtifactsBrowser environmentId={ENV} machineLabel="Mac Studio" connected searchQuery="" onSelectThread={() => undefined} onOpenActions={onOpenActions} />));
    expect(q(host, "artifact-starred-art_a")).not.toBeNull();
    await click(q(host, "artifact-row-actions-art_a"));
    expect(onOpenActions).toHaveBeenCalledWith(starred);
    act(() => root.unmount());
  });

  it("loads the selected artifact directly on its viewer route", async () => {
    mocks.get.mockResolvedValue(AsyncResult.success({ artifact: A, versions: [v(2), v(1)] }));
    mocks.read.mockResolvedValue(AsyncResult.success({ artifact: A, version: v(1), text: "route text" }));
    const host = document.createElement("div");
    const root = createRoot(host);
    const onBack = vi.fn();
    await act(async () => root.render(
      <ArtifactsBrowser environmentId={ENV} machineLabel="Mac Studio" connected searchQuery="" onSelectThread={() => undefined} initialArtifact={A} initialVersion={1} onBack={onBack} />,
    ));
    expect(q(host, "artifact-markdown")?.textContent).toBe("route text");
    expect(mocks.read).toHaveBeenCalledWith({ environmentId: ENV, input: { artifactId: "art_a", version: 1 } });
    expect(mocks.list).not.toHaveBeenCalled();
    await click(host.querySelector('[aria-label="Back to artifacts"]'));
    expect(onBack).toHaveBeenCalledOnce();
    act(() => root.unmount());
  });

  it("lists live artifacts, opens one, switches versions and caches what it read", async () => {
    mocks.list.mockResolvedValue(AsyncResult.success({ records: [B, A], complete: true }));
    mocks.get.mockResolvedValue(AsyncResult.success({ artifact: A, versions: [v(2), v(1, true)] }));
    mocks.read.mockImplementation(async ({ input }: { input: { version: number } }) =>
      AsyncResult.success({ artifact: A, version: v(input.version), text: "text v" + input.version }),
    );
    const { host, unmount } = await render(true);
    expect(q(host, "artifact-source-live")).not.toBeNull();
    const recent = q(host, "artifacts-recent")?.textContent ?? "";
    expect(recent.indexOf("Launch plan")).toBeLessThan(recent.indexOf("Board"));

    await click(q(host, "artifact-row-art_a"));
    expect(q(host, "artifact-markdown")?.textContent).toBe("text v2");
    expect(q(host, "artifact-source-live")).not.toBeNull();
    await click(q(host, "artifact-version-1"));
    expect(q(host, "artifact-markdown")?.textContent).toBe("text v1");
    expect(mocks.read).toHaveBeenLastCalledWith({ environmentId: ENV, input: { artifactId: "art_a", version: 1 } });
    unmount();

    // Reopened offline: the list, versions and the read texts come from the cache, marked as cached.
    const offline = await render(false);
    expect(q(offline.host, "artifact-source-cached")).not.toBeNull();
    expect(q(offline.host, "artifact-source-live")).toBeNull();
    // art_a had a pinned version when it was read, so it now sits under Pinned.
    expect(q(offline.host, "artifacts-pinned")?.textContent).toContain("Launch plan");
    await click(q(offline.host, "artifact-row-art_a"));
    expect(q(offline.host, "artifact-markdown")?.textContent).toBe("text v2");
    expect(q(offline.host, "artifact-source-cached")).not.toBeNull();
    expect((q(offline.host, "artifact-pin-toggle") as HTMLButtonElement).disabled).toBe(true);
    offline.unmount();
  });

  it("asks to connect when nothing was cached before going offline", async () => {
    const { host, unmount } = await render(false);
    expect(q(host, "artifacts-error")?.textContent).toContain("Connect to Mac Studio to browse artifacts");
    expect(mocks.list).not.toHaveBeenCalled();
    unmount();
  });

  it("waits for the connection instead of failing while the machine reconnects", async () => {
    const host = document.createElement("div");
    const root = createRoot(host);
    await act(async () => root.render(
      <ArtifactsBrowser environmentId={ENV} machineLabel="Mac Studio" connected={false} connecting searchQuery="" onSelectThread={() => undefined} />,
    ));
    expect(q(host, "artifacts-waiting")?.textContent).toContain("Waiting for connection…");
    expect(q(host, "artifacts-error")).toBeNull();
    expect(mocks.list).not.toHaveBeenCalled();
    act(() => root.unmount());
  });

  it("waits for the connection to read a version that was never cached", async () => {
    const host = document.createElement("div");
    const root = createRoot(host);
    await act(async () => root.render(
      <ArtifactsBrowser environmentId={ENV} machineLabel="Mac Studio" connected={false} connecting searchQuery="" onSelectThread={() => undefined} initialArtifact={A} />,
    ));
    expect(q(host, "artifact-text-waiting")?.textContent).toContain("Waiting for connection…");
    expect(q(host, "artifact-unavailable")).toBeNull();
    expect(mocks.read).not.toHaveBeenCalled();
    act(() => root.unmount());
  });

  it("disables pinning at 25 pins and shows the host refusal text", async () => {
    const full = Array.from({ length: 26 }, (_, i) => v(26 - i, 26 - i <= 25));
    mocks.list.mockResolvedValue(AsyncResult.success({ records: [A], complete: true }));
    mocks.get.mockResolvedValue(AsyncResult.success({ artifact: A, versions: full }));
    mocks.read.mockResolvedValue(AsyncResult.success({ artifact: A, version: v(26), text: "t" }));
    const { host, unmount } = await render(true);
    await click(q(host, "artifact-row-art_a"));
    expect((q(host, "artifact-pin-toggle") as HTMLButtonElement).disabled).toBe(true);
    expect(q(host, "artifact-pin-note")?.textContent).toContain("25 versions are pinned");

    // A pinned version can be unpinned; a refusal from the host is shown in words.
    mocks.pin.mockResolvedValue(
      AsyncResult.failure(Cause.fail({ code: "failed_precondition", reason: "pinned_version_limit_exceeded", message: "x" })),
    );
    await click(q(host, "artifact-version-25"));
    await click(q(host, "artifact-pin-toggle"));
    expect(mocks.pin).toHaveBeenCalledWith({ environmentId: ENV, input: { artifactId: "art_a", version: 25, pinned: false } });
    expect(q(host, "artifact-pin-error")?.textContent).toContain("already has 25 pinned versions");
    unmount();
  });

  it("updates the list when a server-counted pin is removed", async () => {
    const pinned = { ...A, pinnedCount: 1 };
    mocks.list.mockResolvedValue(AsyncResult.success({ records: [pinned], complete: true }));
    mocks.get.mockResolvedValue(AsyncResult.success({ artifact: pinned, versions: [v(2, true)] }));
    mocks.read.mockResolvedValue(AsyncResult.success({ artifact: pinned, version: v(2, true), text: "t" }));
    mocks.pin.mockResolvedValue(AsyncResult.success({ artifact: { ...pinned, pinnedCount: 0 }, versions: [v(2)] }));
    const { host, unmount } = await render(true);
    await click(q(host, "artifact-row-art_a"));
    await click(q(host, "artifact-pin-toggle"));
    await click(host.querySelector('[aria-label="Back to artifacts"]'));
    expect(q(host, "artifacts-pinned")).toBeNull();
    expect(q(host, "artifacts-recent")?.textContent).toContain("Launch plan");
    unmount();
  });

  it("renders html in the sandboxed visual view", async () => {
    mocks.list.mockResolvedValue(AsyncResult.success({ records: [B], complete: true }));
    mocks.get.mockResolvedValue(AsyncResult.success({ artifact: B, versions: [v(1, false, "art_b")] }));
    mocks.read.mockResolvedValue(AsyncResult.success({ artifact: B, version: v(1, false, "art_b"), text: "<p>hi</p>" }));
    const { host, unmount } = await render(true);
    await click(q(host, "artifact-row-art_b"));
    // The sandboxed view is loaded lazily: wait for it to mount.
    await vi.waitFor(() => expect(q(host, "artifact-sandbox")?.getAttribute("title")).toBe("<p>hi</p>"));
    unmount();
  });
});


describe("ArtifactsBrowser races and pins", () => {
  beforeEach(() => {
    mocks.kv.clear();
    for (const fn of [mocks.list, mocks.get, mocks.read, mocks.pin]) fn.mockReset();
  });

  it("drops a late answer for an artifact that is no longer open", async () => {
    mocks.list.mockResolvedValue(AsyncResult.success({ records: [A, B], complete: true }));
    let releaseA: (value: unknown) => void = () => undefined;
    mocks.get.mockImplementation(({ input }: { input: { artifactId: string } }) =>
      input.artifactId === "art_a"
        ? new Promise((resolve) => {
            releaseA = resolve;
          })
        : Promise.resolve(AsyncResult.success({ artifact: B, versions: [v(1, false, "art_b")] })),
    );
    mocks.read.mockImplementation(async ({ input }: { input: { artifactId: string } }) =>
      AsyncResult.success({ artifact: input.artifactId === "art_a" ? A : B, version: v(1), text: "text of " + input.artifactId }),
    );
    const { host, unmount } = await render(true);
    await click(q(host, "artifact-row-art_a"));
    await click(host.querySelector('[aria-label="Back to artifacts"]'));
    await click(q(host, "artifact-row-art_b"));
    await act(async () => {
      releaseA(AsyncResult.success({ artifact: A, versions: [v(2), v(1, true)] }));
    });
    // Let the late answer and anything it would start run to the end before checking.
    await vi.waitFor(() => expect(mocks.read).toHaveBeenCalledTimes(1));
    expect(host.textContent).toContain("Board");
    expect(host.textContent).not.toContain("Launch plan");
    expect(mocks.read).not.toHaveBeenCalledWith({ environmentId: ENV, input: { artifactId: "art_a", version: 2 } });
    unmount();
  });

  it("moves an artifact to Pinned as soon as a version is pinned here", async () => {
    mocks.list.mockResolvedValue(AsyncResult.success({ records: [A], complete: true }));
    mocks.get.mockResolvedValue(AsyncResult.success({ artifact: A, versions: [v(1)] }));
    mocks.read.mockResolvedValue(AsyncResult.success({ artifact: A, version: v(1), text: "t" }));
    mocks.pin.mockResolvedValue(AsyncResult.success({ artifact: A, versions: [v(1, true)] }));
    const { host, unmount } = await render(true);
    expect(q(host, "artifacts-pinned")).toBeNull();
    await click(q(host, "artifact-row-art_a"));
    await click(q(host, "artifact-pin-toggle"));
    await click(host.querySelector('[aria-label="Back to artifacts"]'));
    expect(q(host, "artifacts-pinned")?.textContent).toContain("Launch plan");
    unmount();
  });
});

describe("ArtifactsBrowser pin answers", () => {
  beforeEach(() => {
    mocks.kv.clear();
    for (const fn of [mocks.list, mocks.get, mocks.read, mocks.pin]) fn.mockReset();
  });

  it("drops a pin answer that arrives after the artifact was closed and opened again", async () => {
    mocks.list.mockResolvedValue(AsyncResult.success({ records: [A], complete: true }));
    mocks.get.mockResolvedValueOnce(AsyncResult.success({ artifact: A, versions: [v(1)] }));
    mocks.read.mockResolvedValue(AsyncResult.success({ artifact: A, version: v(1), text: "t" }));
    let releasePin: (value: unknown) => void = () => undefined;
    mocks.pin.mockImplementation(
      () =>
        new Promise((resolve) => {
          releasePin = resolve;
        }),
    );
    const { host, unmount } = await render(true);
    await click(q(host, "artifact-row-art_a"));
    await click(q(host, "artifact-pin-toggle"));
    await click(host.querySelector('[aria-label="Back to artifacts"]'));
    // Reopened: the machine now reports two versions.
    mocks.get.mockResolvedValueOnce(AsyncResult.success({ artifact: A, versions: [v(2), v(1)] }));
    await click(q(host, "artifact-row-art_a"));
    expect(q(host, "artifact-version-2")).not.toBeNull();
    await act(async () => {
      releasePin(AsyncResult.success({ artifact: A, versions: [v(1, true)] }));
    });
    await vi.waitFor(() => expect(q(host, "artifacts-pinned") ?? q(host, "artifact-viewer")).not.toBeNull());
    // The newer detail stays on screen.
    expect(q(host, "artifact-version-2")).not.toBeNull();
    unmount();
  });

  it("pins Back outside ScrollView in standalone viewer and omits duplicate back bar when useNativeHeader is set while preserving SourceBadge", async () => {
    mocks.list.mockResolvedValue(AsyncResult.success({ records: [A], complete: true }));
    mocks.get.mockResolvedValue(AsyncResult.success({ artifact: A, versions: [v(2)] }));
    mocks.read.mockResolvedValue(AsyncResult.success({ artifact: A, version: v(2), text: "Body" }));

    const { host, unmount } = await render(true);
    await click(q(host, "artifact-row-art_a"));
    const pinnedHeader = q(host, "artifact-viewer-pinned-header");
    const scroll = q(host, "artifact-viewer-scroll");
    const backBtn = host.querySelector('[aria-label="Back to artifacts"]');
    expect(pinnedHeader?.contains(backBtn!)).toBe(true);
    expect(scroll?.contains(backBtn!)).toBe(false);
    await unmount();

    const nativeHost = document.createElement("div");
    const nativeRoot = createRoot(nativeHost);
    await act(async () => {
      nativeRoot.render(
        <ArtifactsBrowser
          environmentId={ENV}
          machineLabel="Mac Studio"
          connected
          searchQuery=""
          initialArtifact={A}
          useNativeHeader
          onSelectThread={() => undefined}
        />,
      );
    });
    expect(q(nativeHost, "artifact-viewer-pinned-header")).toBeNull();
    expect(nativeHost.querySelector('[aria-label="Back to artifacts"]')).toBeNull();
    expect(q(nativeHost, "artifact-source-live")).not.toBeNull();
    act(() => nativeRoot.unmount());
  });
});
