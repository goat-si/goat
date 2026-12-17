// @vitest-environment jsdom
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  get: vi.fn(), goBack: vi.fn(), navigate: vi.fn(),
  phase: "connected",
  kv: new Map<string, string>(),
}));
vi.mock("@react-navigation/native", () => ({ useNavigation: () => ({ goBack: mocks.goBack, navigate: mocks.navigate }) }));
vi.mock("react-native", () => ({ View: ({ children, testID }: { children: ReactNode; testID?: string }) => <div data-testid={testID}>{children}</div>, Pressable: ({ children, onPress }: { children: ReactNode; onPress?: () => void }) => <button onClick={onPress}>{children}</button> }));
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ top: 0, bottom: 0 }) }));
vi.mock("../../state/workspace", () => ({ useWorkspaceState: () => ({ environments: [{ environmentId: "env", connectionState: mocks.phase }] }) }));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => mocks.get }));
vi.mock("../../i18n/safeGT", () => ({ useSafeGT: () => (text: string) => text }));
vi.mock("../../components/ui/AppText", () => ({ AppText: ({ children }: { children: ReactNode }) => <span>{children}</span> }));
vi.mock("../../components/ui/AppBar", () => ({
  AppBar: ({ title, onBack }: { title: string; onBack?: () => void }) => (
    <header data-testid="native-app-bar" data-title={title}>
      {onBack ? <button type="button" aria-label="Back" onClick={onBack}>Back</button> : null}
    </header>
  ),
}));
vi.mock("../../components/ui/AppActivityIndicator", () => ({ AppActivityIndicator: () => <span /> }));
vi.mock("../../persistence/hot-shell-store", () => ({
  defaultHotShellKvStore: {
    getStringSync: (k: string) => mocks.kv.get(k) ?? null,
    setStringSync: (k: string, v: string) => void mocks.kv.set(k, v),
    deleteKeySync: (k: string) => void mocks.kv.delete(k),
  },
}));
vi.mock("./useArtifactCache", async () => {
  const { createArtifactCache } = await import("./artifactsCache");
  const { defaultHotShellKvStore } = await import("../../persistence/hot-shell-store");
  const { useState } = await import("react");
  return { useArtifactCache: () => useState(() => createArtifactCache(defaultHotShellKvStore, "env"))[0] };
});
vi.mock("./artifactsClient", () => ({ getArtifactCommand: {} }));
vi.mock("./ArtifactsBrowser", () => ({
  ArtifactsBrowser: (props: { initialArtifact: { title: string }; connecting?: boolean; useNativeHeader?: boolean }) => (
    <div
      data-testid="viewer"
      data-connecting={String(props.connecting === true)}
      data-native-header={String(props.useNativeHeader === true)}
    >
      {props.initialArtifact.title}
    </div>
  ),
}));
import type { HotShellKvStore } from "../../persistence/hot-shell-store";
import { createArtifactCache } from "./artifactsCache";
import { ArtifactViewerScreen } from "./ArtifactViewerScreen";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const record = { artifactId: "art_a", title: "Plan", kind: "markdown", latestVersion: 1, latestVersionId: "artv_1", updatedAtMs: 2, createdAtMs: 1 };
const cache = () => createArtifactCache({
  getStringSync: (k: string) => mocks.kv.get(k) ?? null,
  setStringSync: (k: string, v: string) => void mocks.kv.set(k, v),
  deleteKeySync: (k: string) => void mocks.kv.delete(k),
} as unknown as HotShellKvStore, "env");

async function render() {
  const host = document.createElement("div"); const root = createRoot(host);
  await act(async () => root.render(<ArtifactViewerScreen route={{ params: { environmentId: "env", machineLabel: "Mac", artifactId: "art_a" } }} />));
  return { host, root };
}

beforeEach(() => {
  mocks.get.mockReset();
  mocks.kv.clear();
  mocks.phase = "connected";
});

it("purges earlier copies after denial on an uncached deep link", async () => {
  cache().writeList([{ ...record, artifactId: "other" }], Date.now());
  mocks.get.mockResolvedValue(AsyncResult.failure(Cause.fail({ code: "permission_denied" })));
  const { root } = await render();
  expect(cache().readList()).toBeNull();
  act(() => root.unmount());
});

it("resolves an artifact id from a thread before opening the viewer", async () => {
  mocks.get.mockResolvedValue(AsyncResult.success({ artifact: { artifactId: "art_a", title: "Plan" }, versions: [] }));
  const { host, root } = await render();
  expect(mocks.get).toHaveBeenCalledWith({ environmentId: "env", input: { artifactId: "art_a" } });
  expect(host.querySelector('[data-testid="viewer"]')?.textContent).toBe("Plan");
  act(() => root.unmount());
});

it("opens the cached copy while the machine is reconnecting", async () => {
  mocks.phase = "reconnecting";
  cache().writeDetail({ artifact: record, versions: [] }, 1);
  const { host, root } = await render();
  expect(host.querySelector('[data-testid="viewer"]')?.textContent).toBe("Plan");
  expect(host.querySelector('[data-testid="viewer"]')?.getAttribute("data-connecting")).toBe("true");
  expect(host.textContent).not.toContain("Could not load artifacts");
  expect(mocks.get).not.toHaveBeenCalled();
  act(() => root.unmount());
});

it("opens an artifact known only from the cached list while connecting", async () => {
  mocks.phase = "connecting";
  cache().writeList([record], 1);
  const { host, root } = await render();
  expect(host.querySelector('[data-testid="viewer"]')?.textContent).toBe("Plan");
  act(() => root.unmount());
});

it("waits for the connection instead of failing when nothing is cached", async () => {
  mocks.phase = "reconnecting";
  const { host, root } = await render();
  expect(host.querySelector('[data-testid="artifact-viewer-waiting"]')?.textContent).toContain("Waiting for connection…");
  expect(host.textContent).not.toContain("Could not load artifacts");
  expect(host.textContent).not.toContain("Retry");
  expect(mocks.get).not.toHaveBeenCalled();

  mocks.get.mockResolvedValue(AsyncResult.success({ artifact: record, versions: [] }));
  mocks.phase = "connected";
  await act(async () => root.render(<ArtifactViewerScreen route={{ params: { environmentId: "env", machineLabel: "Mac", artifactId: "art_a" } }} />));
  expect(host.querySelector('[data-testid="viewer"]')?.textContent).toBe("Plan");
  act(() => root.unmount());
});

it("still reports a failed read once the machine is connected", async () => {
  mocks.get.mockResolvedValue(AsyncResult.failure(Cause.fail(new Error("boom"))));
  const { host, root } = await render();
  expect(host.textContent).toContain("Could not load artifacts");
  expect(host.textContent).toContain("Retry");
  expect(host.querySelector('[data-testid="artifact-viewer-waiting"]')).toBeNull();
  act(() => root.unmount());
});

it("reports an offline machine without a cached copy as an error", async () => {
  mocks.phase = "offline";
  const { host, root } = await render();
  expect(host.textContent).toContain("Could not load artifacts");
  expect(host.querySelector('[data-testid="artifact-viewer-waiting"]')).toBeNull();
  act(() => root.unmount());
});

it("renders one native AppBar across loading and ready states and passes useNativeHeader to ArtifactsBrowser", async () => {
  mocks.phase = "reconnecting";
  const { host, root } = await render();
  const loadingBar = host.querySelector('[data-testid="native-app-bar"]');
  expect(loadingBar?.getAttribute("data-title")).toBe("Artifact");
  expect(host.textContent).not.toContain("Back to artifacts");

  mocks.get.mockResolvedValue(AsyncResult.success({ artifact: record, versions: [] }));
  mocks.phase = "connected";
  await act(async () => root.render(<ArtifactViewerScreen route={{ params: { environmentId: "env", machineLabel: "Mac", artifactId: "art_a" } }} />));
  expect(host.querySelector('[data-testid="native-app-bar"]')?.getAttribute("data-title")).toBe("Plan");
  expect(host.querySelector('[data-testid="viewer"]')?.getAttribute("data-native-header")).toBe("true");

  mocks.goBack.mockReset();
  await act(async () => {
    host.querySelector<HTMLButtonElement>('[data-testid="native-app-bar"] button[aria-label="Back"]')?.click();
  });
  expect(mocks.goBack).toHaveBeenCalledOnce();
  act(() => root.unmount());
});
