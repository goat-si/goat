// @vitest-environment jsdom
import fs from "node:fs";
import path from "node:path";
import { act, createElement, Profiler } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../surfaces.ts", () => ({
  useTerminalRuntimeRevision: () => 0,
  terminalRuntimeOf: () => ({ status: "running", exitCode: null, signal: null, commandRunning: false, lastActivityAt: null, needsYou: null }),
}));

import { groupTerminalRows, SidebarTerminals } from "./SidebarTerminals.tsx";
import { SIDEBAR_TERMINALS_SPLIT_KEY } from "./sidebarSplit.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;
let commits = 0;

const machine = (threadId: string) => threadId.startsWith("remote")
  ? { id: "n2", name: "studio", offline: threadId.includes("off") }
  : { id: "local", name: "This machine", offline: false };

function render() {
  act(() => {
    root.render(createElement(Profiler, { id: "terminals", onRender: () => { commits++; } },
      createElement(SidebarTerminals, {
        rows: [],
        openInActiveSpace: new Set<string>(),
        machineOf: machine,
        threadTitle: (id: string) => id,
        terminalTitle: (row: { label: string }) => row.label,
        onOpenTerminal: () => {},
        quickTerminalShortcut: "\u2318\u2325T",
      })));
  });
}

beforeEach(() => {
  localStorage.clear();
  localStorage.setItem(SIDEBAR_TERMINALS_SPLIT_KEY, JSON.stringify({ folded: false, openHeight: 200 }));
  commits = 0;
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(() => ({ left: 0, top: 0, width: 240, height: 1000, right: 240, bottom: 1000, x: 0, y: 0, toJSON: () => ({}) }) as DOMRect);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.restoreAllMocks();
});

describe("SidebarSplit", () => {
  it("drags with the CSS variable only (no React commit), snap-folds below 76px and commits once on release", () => {
    render();
    const dock = host.querySelector<HTMLElement>("[data-sidebar-terminals]") as HTMLElement;
    const handle = host.querySelector<HTMLElement>("[data-sidebar-split]") as HTMLElement;
    expect(dock.style.getPropertyValue("--sidebar-terminals-height")).toBe("200px");
    const before = commits;
    act(() => { handle.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, button: 0, clientY: 800 })); });
    const heights: string[] = [];
    for (const raw of [150, 100, 77, 75, 90, 96]) {
      act(() => { handle.dispatchEvent(new MouseEvent("pointermove", { clientY: 1000 - raw })); });
      heights.push(dock.style.getPropertyValue("--sidebar-terminals-height"));
    }
    expect(heights).toEqual(["150px", "112px", "112px", "28px", "28px", "112px"]);
    expect(commits).toBe(before);
    act(() => { handle.dispatchEvent(new MouseEvent("pointermove", { clientY: 1000 - 60 })); });
    act(() => { handle.dispatchEvent(new MouseEvent("pointerup", {})); });
    expect(commits).toBe(before + 1);
    expect(dock.dataset.folded).toBe("true");
    expect(JSON.parse(localStorage.getItem(SIDEBAR_TERMINALS_SPLIT_KEY) as string)).toEqual({ folded: true, openHeight: 112 });
  });
});

describe("terminal groups", () => {
  // MUX-3: the classifier (terminalRows.ts classifyTerminalRow) decides; this only groups by its answer.
  const classify = (active: ReadonlySet<string>) => (row: { threadId: string; live: boolean }, m: { offline: boolean }) =>
    m.offline ? "offline" as const : !row.live || !active.has(row.threadId) ? "idle" as const : "active" as const;

  it("groups by machine, folds idle and exited ones, and keeps offline machines apart", () => {
    const row = (threadId: string, terminalId: string, live = true) => ({ threadId, terminalId, label: terminalId, cwd: "/", live, shell: null, hostTitle: "" });
    const groups = groupTerminalRows(
      [row("t-active", "a1"), row("remote-active", "r1"), row("t-idle", "i1"), row("t-active", "x1", false), row("remote-off", "o1")],
      machine,
      classify(new Set(["t-active", "remote-active"])),
    );
    expect(groups.hosts.map((h) => [h.machine.id, h.rows.map((r) => r.terminalId)])).toEqual([["local", ["a1"]], ["n2", ["r1"]]]);
    expect(groups.idle.map((r) => r.terminalId)).toEqual(["i1", "x1"]);
    expect(groups.offline.map((r) => r.terminalId)).toEqual(["o1"]);
  });

  it("files a row where the classifier says", () => {
    const row = { threadId: "t-open", terminalId: "n1", label: "n1", cwd: "/", live: true, shell: null, hostTitle: "" };
    expect(groupTerminalRows([row], machine, classify(new Set())).idle).toEqual([row]);
    expect(groupTerminalRows([row], machine, classify(new Set(["t-open"]))).hosts[0]?.rows).toEqual([row]);
  });

  it("styles the Terminals drawer as a concentric 8px recessed tray with no full-width border-top cut line", () => {
    const muxCss = fs.readFileSync(path.join(import.meta.dirname, "mux.css"), "utf8");
    const trayBlock = muxCss.match(/\.goat-mux-terminals\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(trayBlock).not.toContain("border-top");
    expect(trayBlock).toContain("margin: 0 6px 6px;");
    // 6px inside the 14px well: 8px, and still concentric if the well's corner ever changes.
    expect(trayBlock).toContain("border-radius: calc(var(--well-radius) - 6px);");
    expect(fs.readFileSync(path.join(import.meta.dirname, "../app.css"), "utf8")).toContain("--well-radius: 14px;");
    expect(trayBlock).toContain("background-color: var(--surface-code-well);");
    expect(trayBlock).toContain("overflow: visible;");
    expect(muxCss).toContain(".goat-mux-terminals-bar:focus-visible");
  });
});

