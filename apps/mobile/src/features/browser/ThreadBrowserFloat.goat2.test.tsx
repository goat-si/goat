// @vitest-environment jsdom
import { EnvironmentId, ThreadId } from "@goat/contracts";
import * as Option from "effect/Option";
import { expect, it, vi } from "vite-plus/test";
import type { ReactNode } from "react";

const data = vi.hoisted(() => ({ state: null as any, tabs: [] as never[] }));
vi.mock("@react-navigation/native", () => ({ useIsFocused: () => true }));
vi.mock("react-native-reanimated", () => ({ default: { View: (props: { children?: ReactNode }) => <div>{props.children}</div> }, FadeIn: { duration: () => ({ reduceMotion: () => undefined }) }, FadeOut: { duration: () => ({ reduceMotion: () => undefined }) }, ReduceMotion: { System: "system" } }));
vi.mock("../../lib/appState", () => ({ useAppForeground: () => true }));
vi.mock("../../state/preview", () => ({ useThreadServerBrowserTabs: () => ({ tabs: data.tabs, loaded: true }) }));
vi.mock("../../state/session", () => ({ usePreparedConnection: () => Option.none(), useEnvironmentIsGoat2Pen: () => true }));
vi.mock("../../state/goat2PhoneCapabilities", () => ({ useGoat2BrowserOwners: () => data.state }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: (props: { name: string }) => <span>{props.name === "cursorarrow" ? "Agent cursor" : ""}</span> }));
vi.mock("./PreviewStreamWebView", () => ({ PreviewStreamWebView: () => null }));
vi.mock("./useGoat2LiveView", () => ({ useGoat2LiveView: () => ({ frame: null, unavailableReason: null }) }));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({ useAppearancePreferences: () => ({ themeVariables: { "--color-sheet-solid": "white" } }) }));

import { createNativeMemoryHarness, renderNative } from "../../testing/memoryNativeHarness";
vi.doMock("../../state/session", () => ({ usePreparedConnection: () => Option.none(), useEnvironmentIsGoat2Pen: () => true }));
const { ThreadBrowserFloat } = await import("./ThreadBrowserFloat");

const card = (connected = true, hasBrowserWork = true) => <ThreadBrowserFloat environmentId={EnvironmentId.make("env")} threadId={ThreadId.make("t")} enabled={false} top={0} onOpen={() => {}} {...{ connected, hasBrowserWork }} />;
const runtimeTabId = JSON.stringify(["env", "t", null, "tab"]);
const owner = (value: string) => ({ type: "browser_tab_owner", threadId: "t", tabId: runtimeTabId, owner: value, sequence: 1, generation: 1, title: "Example", url: "https://example.test/" });
const cursor = { identity: { targetId: runtimeTabId, generation: 1, sequence: 1 }, phase: "moving", point: { fx: 0.5, fy: 0.5 } };
const state = (ready: boolean, value?: string) => ({ ready, epoch: ready ? "epoch" : null, machine: "Mac", tabs: value ? { [runtimeTabId]: owner(value) } : {}, cursors: { [runtimeTabId]: cursor } });

it("shows a browser placeholder while owner replay is incomplete", async () => {
  data.state = state(false);
  const harness = createNativeMemoryHarness();
  const view = renderNative(harness, card());
  try {
    await view.render();
    expect(view.container.textContent).toContain("Browser");
    data.state = state(true);
    await view.rerender(card());
    expect(view.container.textContent).toContain("Browser");
  } finally { await view.unmount(); harness.dispose(); }
});

it("does not create a browser card in a thread without browser activity", async () => {
  data.state = { ...state(true), cursors: {} };
  const harness = createNativeMemoryHarness();
  const view = renderNative(harness, card(true, false));
  try { await view.render(); expect(view.container.textContent).toBe(""); }
  finally { await view.unmount(); harness.dispose(); }
});

it("keeps a browser placeholder after the connection is lost", async () => {
  data.state = state(true, "agent");
  const harness = createNativeMemoryHarness();
  const view = renderNative(harness, card(true, false));
  try {
    await view.render();
    expect(view.container.textContent).toContain("Browser");
    await view.rerender(card(false, false));
    expect(view.container.textContent).toContain("Browser");
    expect(view.container.textContent).not.toContain("Example");
  } finally { await view.unmount(); harness.dispose(); }
});

it("never renders supplied agent title or address, but keeps the pill and cursor", async () => {
  data.state = state(true, "agent");
  const harness = createNativeMemoryHarness();
  const view = renderNative(harness, card());
  try {
    await view.render();
    expect(view.container.textContent).not.toContain("Example");
    expect(view.container.textContent).not.toContain("https://example.test/");
    expect(view.container.textContent).toContain("in GOAT browser · Mac");
    expect(view.container.textContent).toContain("Agent cursor");
    const { title: _title, url: _url, ...withoutMetadata } = owner("agent");
    data.state = { ...state(true, "agent"), tabs: { [runtimeTabId]: withoutMetadata } };
    await view.rerender(card());
    expect(view.container.textContent).toContain("Browser");
    expect(view.container.textContent).toContain("in GOAT browser · Mac");
    expect(view.container.textContent).toContain("Agent cursor");
  } finally { await view.unmount(); harness.dispose(); }
});

it("keeps the browser engine and machine visible as separate pill labels", async () => {
  data.state = state(true, "agent");
  const harness = createNativeMemoryHarness();
  const view = renderNative(harness, card());
  try {
    await view.render();
    const labels = [...view.container.querySelectorAll("span")].map((element) => element.textContent);
    expect(labels).toContain("in GOAT browser");
    expect(labels).toContain(" · Mac");
    expect(view.container.textContent).not.toContain("Example");
    expect(view.container.textContent).not.toContain("https://example.test/");
  } finally { await view.unmount(); harness.dispose(); }
});

it("shows the agent cursor and keeps person, unknown and disconnect visible", async () => {
  data.state = state(true, "agent");
  const harness = createNativeMemoryHarness();
  const view = renderNative(harness, card());
  try {
    await view.render();
    expect(view.container.textContent).toContain("Browser");
    expect(view.container.textContent).not.toContain("Example");
    expect(view.container.textContent).not.toContain("https://example.test/");
    expect(view.container.textContent).toContain("in GOAT browser · Mac");
    expect(view.container.textContent).toContain("Agent cursor");
    await view.rerender(card(false));
    expect(view.container.textContent).toContain("Browser");
    expect(view.container.textContent).not.toContain("Example");
    await view.rerender(card());
    data.state = { ...state(true, "agent"), cursors: { other: cursor } };
    await view.rerender(card());
    expect(view.container.textContent).not.toContain("Agent cursor");
    for (const next of [state(true, "person"), state(true, "unknown"), state(false, "agent")] as const) {
      data.state = next;
      await view.rerender(card());
      expect(view.container.textContent).toContain("Browser");
      expect(view.container.textContent).not.toContain("Example");
      expect(view.container.textContent).not.toContain("https://example.test/");
      expect(view.container.textContent).not.toContain("Agent cursor");
    }
  } finally { await view.unmount(); harness.dispose(); }
});

it("invokes onOpen(tabId) when tapping agent- and person-owned tabs", async () => {
  const onOpen = vi.fn();
  data.state = state(true, "agent");
  const harness = createNativeMemoryHarness();
  const view = renderNative(
    harness,
    <ThreadBrowserFloat
      environmentId={EnvironmentId.make("env")}
      threadId={ThreadId.make("t")}
      enabled={false}
      top={0}
      onOpen={onOpen}
      connected
      hasBrowserWork
    />,
  );
  try {
    await view.render();
    await view.click("Open live view");
    expect(onOpen).toHaveBeenCalledTimes(1);
    expect(onOpen).toHaveBeenCalledWith(runtimeTabId);

    onOpen.mockClear();
    data.state = state(true, "person");
    await view.rerender(
      <ThreadBrowserFloat
        environmentId={EnvironmentId.make("env")}
        threadId={ThreadId.make("t")}
        enabled={false}
        top={0}
        onOpen={onOpen}
        connected
        hasBrowserWork
      />,
    );
    expect(view.container.textContent).toContain("Browser");
    await view.click("Open live view");
    expect(onOpen).toHaveBeenCalledWith(runtimeTabId);
  } finally {
    await view.unmount();
    harness.dispose();
  }
});
