// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { RunId } from "@goat2/contracts";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore.ts";
import { openUrlInPreview } from "../browser/openFileInPreview.ts";
import { openDiffTab, openFileTab, openPanelTab } from "./openPanelTab.ts";
import { openFileAfterLookup } from "./openFileAfterLookup.ts";
import { decodePanelTab, encodePanelTab } from "./panelHandoff.ts";
import { canShowRightPanel, installRightPanelHost } from "./panelHost.ts";
import { rightPanelThreadRef } from "./rightPanelControls.ts";

const shown = rightPanelThreadRef("t-shown");
const other = rightPanelThreadRef("t-other");
const panel = (ref: typeof shown) => selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref);
const reveal = vi.fn();
const openThread = vi.fn();
const open = vi.fn();
let here: typeof shown | null = shown;
let view = { key: "overview", panel: false };
let uninstall = () => {};

beforeEach(() => {
  here = shown;
  view = { key: "overview", panel: false };
  useRightPanelStore.setState({ byThreadKey: {}, userActionRevisionByThreadKey: {} });
  uninstall = installRightPanelHost({ panelRef: () => here, reveal, view: () => view, openThread });
  vi.stubGlobal("open", open.mockReturnValue({ focus: () => {} }));
});
afterEach(() => {
  uninstall();
  vi.unstubAllGlobals();
  vi.useRealTimers();
  vi.clearAllMocks();
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
});

const opened = () => open.mock.calls.map(([url]) => new URL(String(url)));

it("opens every kind of tab in the panel on screen and shows it", () => {
  openFileTab(shown, "src/a.ts", 4);
  openDiffTab(shown, undefined, { runId: RunId.make("run-1") });
  openPanelTab(shown, (store) => store.openAgents(shown, "agent-1"));
  expect(panel(shown).surfaces.map((surface) => surface.kind)).toEqual(["file", "diff", "agents"]);
  expect(reveal).toHaveBeenCalledTimes(3);
  expect(open).not.toHaveBeenCalled();
});

it("web: another thread's file and diff open in a tab of their own, the rest in that thread", () => {
  openFileTab(other, "src/a.ts", 4);
  openDiffTab(other, undefined, { runId: RunId.make("run-1"), filePath: "src/a.ts" });
  openFileTab(other, "/etc/hosts");
  const [file, diff, thread] = opened();
  expect([file?.pathname, file?.searchParams.get("path"), file?.searchParams.get("line")]).toEqual(["/popout/thread/t-other", "src/a.ts", "4"]);
  expect([diff?.searchParams.get("surface"), diff?.searchParams.get("turnId")]).toEqual(["diff", "run-1"]);
  expect([thread?.pathname, thread?.searchParams.get("panel")]).toEqual(["/threads/t-other", "1"]);
  // Only the file no window can show is kept in that thread's panel, where the new tab finds it.
  expect(panel(other).surfaces.map((surface) => surface.id)).toEqual(["file:/etc/hosts"]);
  expect(reveal).not.toHaveBeenCalled();
});

it("desktop: another thread's artifact opens in the main window", () => {
  Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { threadPopouts: {} } });
  openPanelTab(other, (store) => store.openArtifact(other, { artifactId: "a1", machine: null, title: "Report", version: 2 }));
  expect(openThread).toHaveBeenCalledWith(other);
  expect(open).not.toHaveBeenCalled();
});

it("a search that answers after the person went to another thread opens nothing there", async () => {
  let answer = (_path: string | null) => {};
  const lookup = new Promise<string | null>((resolve) => { answer = resolve; });
  const done = openFileAfterLookup({ panelRef: shown, written: "http.ts", line: 2, lookup, isLatest: () => true });
  here = other;
  answer("src/http.ts");
  await done;
  expect(open).not.toHaveBeenCalled();
  expect(openThread).not.toHaveBeenCalled();
  expect(reveal).not.toHaveBeenCalled();
  expect(panel(shown).activeSurfaceId).toBe("file:src/http.ts");
});

it("a search that answers after the person opened a worker leaves the worker on screen", async () => {
  let answer = (_path: string | null) => {};
  const lookup = new Promise<string | null>((resolve) => { answer = resolve; });
  const done = openFileAfterLookup({ panelRef: shown, written: "http.ts", line: 2, lookup, isLatest: () => true });
  view = { key: "worker", panel: false };
  answer("src/http.ts");
  await done;
  expect(reveal).not.toHaveBeenCalled();
  expect(panel(shown).surfaces).toEqual([]);
});

it("web: a tab waiting for its file closes when the thread was opened here meanwhile", async () => {
  const close = vi.fn();
  open.mockReturnValue({ closed: false, opener: null, location: { replace: vi.fn() }, close });
  const done = openFileAfterLookup({ panelRef: other, written: "http.ts", line: 2, lookup: Promise.resolve("src/http.ts"), isLatest: () => true });
  here = other;
  await done;
  expect(close).toHaveBeenCalledTimes(1);
  expect(panel(other).activeSurfaceId).toBe("file:src/http.ts");
});

it("a handed-over file scrolls again in a window that already shows it", () => {
  const store = useRightPanelStore.getState();
  store.openFile(shown, "a.ts", 3);
  const before = panel(shown).surfaces[0] as { revealRequestId: number };
  store.showSurface(shown, { id: "file:a.ts", kind: "file", relativePath: "a.ts", revealLine: 90, revealRequestId: before.revealRequestId });
  expect(panel(shown).surfaces).toMatchObject([{ revealLine: 90, revealRequestId: before.revealRequestId + 1 }]);
});

it("web: a searched file's tab is opened during the click and pointed at the match", async () => {
  const replace = vi.fn();
  open.mockReturnValue({ closed: false, opener: null, location: { replace }, close: () => {} });
  const done = openFileAfterLookup({ panelRef: other, written: "http.ts", line: 2, lookup: Promise.resolve("src/http.ts"), isLatest: () => true });
  expect(open).toHaveBeenCalledWith("", "_blank");
  await done;
  expect(open).toHaveBeenCalledTimes(1);
  expect(new URL(String(replace.mock.calls[0]?.[0])).searchParams.get("path")).toBe("src/http.ts");
});

it("a web page opens in the browser tab only of the panel on screen, and a background one leaves it alone", async () => {
  Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { preview: {} } });
  expect((await openUrlInPreview({ threadRef: other, url: "https://example.com/" }))._tag).toBe("Failure");
  expect((await openUrlInPreview({ threadRef: shown, url: "https://example.com/", background: true }))._tag).toBe("Success");
  expect(reveal).not.toHaveBeenCalled();
  expect((await openUrlInPreview({ threadRef: shown, url: "https://example.com/" }))._tag).toBe("Success");
  expect(reveal).toHaveBeenCalledTimes(1);
});

it("hands a tab over as text and refuses text that is not one", () => {
  useRightPanelStore.getState().openArtifact(shown, { artifactId: "a1", machine: null, title: "Report", version: 2 });
  const text = encodePanelTab(shown);
  expect(decodePanelTab(shown, text ?? "")).toMatchObject({ kind: "artifact", artifactId: "a1", version: 2 });
  for (const bad of ["", "null", "[]", '{"kind":"artifact"}', '{"id":"x","kind":"artifact","artifactId":3}', '{"id":"terminal:x","kind":"terminal"}']) expect(decodePanelTab(shown, bad)).toBeNull();
  expect(encodePanelTab(other)).toBeNull();
});

it("assumes a panel only where no window said otherwise", () => {
  expect(canShowRightPanel(other)).toBe(false);
  here = null;
  expect(canShowRightPanel(shown)).toBe(false);
  uninstall();
  expect(canShowRightPanel(other)).toBe(true);
});
