// @vitest-environment jsdom
// P14-4b: when the threads start screen draws a terminal (the start thread's open drawer, a restored Space's terminal
// pane), main.tsx waits for preloadStartTerminals, and both deferred terminal surfaces then draw in their first render.
// renderToStaticMarkup runs no effects, so its output is what the first commit paints.
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import { ThreadId } from "@goat2/contracts";
import type { ComponentProps } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { dropOnStage, EMPTY_SPACES, type MuxEntity } from "../mux/spaces.ts";
import { serializeSpaces } from "../mux/spacesStore.ts";
import { SPACES_STORAGE_KEY } from "../mux/spacesStorageKey.ts";
import type { PersistentThreadTerminalDrawer, PersistentThreadTerminalPanelProps } from "../components/PersistentThreadTerminals";

vi.mock("../components/PersistentThreadTerminals", async () => {
  const { createElement } = await import("react");
  return {
    PersistentThreadTerminalDrawer: () => createElement("p", null, "drawer"),
    PersistentThreadTerminalPanel: () => createElement("p", null, "panel"),
  };
});

const threadId = ThreadId.make("thr-1");
const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, threadId);
const drawerProps: ComponentProps<typeof PersistentThreadTerminalDrawer> = {
  threadRef,
  threadId,
  active: true,
  composerHeight: 0,
  launchContext: null,
  splitShortcutLabel: undefined,
  splitVerticalShortcutLabel: undefined,
  newShortcutLabel: undefined,
  closeShortcutLabel: undefined,
  keybindings: [],
  onAddTerminalContext: () => {},
};
const panelProps: PersistentThreadTerminalPanelProps = {
  threadRef,
  threadId,
  surface: { id: "terminal:mux:t1", kind: "terminal", resourceId: "t1", terminalIds: ["t1"], activeTerminalId: "t1" },
  cwd: "/w",
  visible: true,
  keybindings: [],
};

/** A fresh module graph: the deferred surfaces' loaded state and the terminal store start empty, as on a page load. */
async function freshPage() {
  vi.resetModules();
  const terminals = await import("./deferredThreadTerminals.tsx");
  const { useTerminalUiStateStore } = await import("../terminalUiStateStore");
  return { ...terminals, useTerminalUiStateStore };
}

/** What the Spaces store persists for a Space holding a chat and a terminal pane. */
function storeSpaceWithTerminal() {
  const chat: MuxEntity = { kind: "chat", threadKey: scopedThreadKey(threadRef) };
  const terminal: MuxEntity = { kind: "terminal", threadKey: scopedThreadKey(threadRef), terminalId: "t1", machineId: "local", cwd: "/w" };
  const created = dropOnStage(EMPTY_SPACES, { entity: terminal, zone: "bottom", singleEntity: chat, maxPanes: 6, now: 1 });
  expect(created.outcome).toBe("created_space");
  localStorage.setItem(SPACES_STORAGE_KEY, serializeSpaces(created.state));
}

beforeEach(() => localStorage.clear());
afterEach(() => localStorage.clear());

it("a restored Space terminal pane draws in the first render once the start preload settles", async () => {
  storeSpaceWithTerminal();
  const page = await freshPage();
  const start = page.preloadStartTerminals({ mode: "threads", threadId: null });
  expect(start).not.toBeNull();
  await start;
  expect(renderToStaticMarkup(<page.DeferredPersistentThreadTerminalPanel {...panelProps} />)).toBe("<p>panel</p>");
  expect(renderToStaticMarkup(<page.DeferredPersistentThreadTerminalDrawer {...drawerProps} />)).toBe("<p>drawer</p>");
});

it("the start thread's open drawer preloads the terminal chunk, and the drawer draws in its first render", async () => {
  const page = await freshPage();
  page.useTerminalUiStateStore.getState().setTerminalOpen(threadRef, true);
  await page.preloadStartTerminals({ mode: "threads", threadId });
  expect(renderToStaticMarkup(<page.DeferredPersistentThreadTerminalDrawer {...drawerProps} />)).toBe("<p>drawer</p>");
});

it("a stored thread id that is not a valid ThreadId does not hide a restored Space terminal pane", async () => {
  storeSpaceWithTerminal();
  const page = await freshPage();
  expect(page.startDrawsTerminals({ mode: "threads", threadId: "   " })).toBe(true);
});

it("nothing preloads when the start screen draws no terminal", async () => {
  const page = await freshPage();
  expect(page.preloadStartTerminals({ mode: "threads", threadId })).toBeNull();
  expect(page.preloadStartTerminals({ mode: "threads", threadId: "   " })).toBeNull();
  // Another thread's open drawer is not the start thread's.
  page.useTerminalUiStateStore.getState().setTerminalOpen(scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("thr-2")), true);
  expect(page.preloadStartTerminals({ mode: "threads", threadId })).toBeNull();
  expect(renderToStaticMarkup(<page.DeferredPersistentThreadTerminalPanel {...panelProps} />)).toBe("");
  storeSpaceWithTerminal();
  expect(page.preloadStartTerminals({ mode: "bots", threadId: null })).toBeNull();
});
