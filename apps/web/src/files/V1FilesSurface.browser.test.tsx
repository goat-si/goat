// P3-F done criteria 7 and the tree layout (PRD part3/files.md "트리는 패널 오른쪽 끝", decision 8), in Chromium: the
// Files tab puts v1's tree at the right edge at 216px, folds it below 480px of panel width, and keeps a manual open or
// close per tab. Served by the demo host's workspace frames.
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { ThreadId } from "@goat2/contracts";
import { V1Boundary } from "../V1Boundary";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { useRightPanelStore } from "../rightPanelStore";
import { rightPanelThreadRef, V1ThreadRightPanel } from "../rightPanel/V1ThreadRightPanel";
import { notifyWorkspaceMutation } from "./hostFiles";
import { FILES_TREE_WIDTH, V1FilesSurface } from "./V1FilesSurface";
// V1FilesSurface lazy-loads this panel on the first selection, and the file read starts inside it. Loaded with the
// file (outside every test's timeout), so a test's read and render assertions measure the surface, not a cold module
// graph under CPU load.
import "../components/files/FilePreviewPanel";
// v1's PDF fixture (apps/web/src/components/files/pdf/fixtures/mixed.pdf @916b5ccc1b2): three pages of text.
import mixedPdfUrl from "./fixtures/mixed.pdf?url";

const cleanups: Array<() => void> = [];
const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("p3f-test"));
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  localStorage.clear();
});

function mount(width: number, surfaceId = "files-1") {
  const box = document.createElement("div");
  box.style.cssText = `display:flex;width:${width}px;height:500px`;
  document.body.append(box);
  const root = createRoot(box);
  const client = new HostClient(new FakeHost(demoWorld(), {}), { outbox: memoryStorage(), cache: null, demo: "test" });
  const render = (id: string) =>
    root.render(
      <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
        <V1Boundary style={{ display: "flex", flex: "1 1 0%", height: "100%", minWidth: 0 }}>
          <V1FilesSurface key={id} cwd="/demo/web-dashboard" surfaceId={id} threadRef={threadRef} />
        </V1Boundary>
      </HostProvider>,
    );
  render(surfaceId);
  cleanups.push(() => {
    root.unmount();
    box.remove();
    client.close();
  });
  return { box, render };
}

const tree = (box: HTMLElement) => box.querySelector<HTMLElement>("[data-files-tree]");
const treeOpen = (box: HTMLElement) => tree(box)?.getAttribute("data-files-tree-open") === "true";
const toggle = (box: HTMLElement) => box.querySelector<HTMLButtonElement>("[data-files-tree-toggle]");
/** The toggle's pressed state, once the surface has drawn and measured itself. */
const pressed = (box: HTMLElement) => toggle(box)?.getAttribute("aria-pressed") ?? null;

it("bounds mounted file rows and navigates to the last row in a large folder", async () => {
  const box = document.createElement("div");
  box.style.cssText = "display:flex;width:900px;height:500px";
  document.body.append(box);
  const root = createRoot(box);
  const world = demoWorld();
  world.hostFiles = Object.fromEntries(Array.from({ length: 5000 }, (_, i) => [`/large/file-${String(i).padStart(4, "0")}.txt`, "content"]));
  const client = new HostClient(new FakeHost(world, {}), { outbox: memoryStorage(), cache: null, demo: "test" });
  cleanups.push(() => { root.unmount(); box.remove(); client.close(); });
  root.render(
    <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
      <V1Boundary style={{ display: "flex", flex: "1 1 0%", height: "100%", minWidth: 0 }}>
        <V1FilesSurface cwd="/large" surfaceId="large-files" threadRef={threadRef} />
      </V1Boundary>
    </HostProvider>,
  );
  const shadow = () => box.querySelector("file-tree-container")?.shadowRoot;
  await expect.poll(() => shadow()?.querySelectorAll('[role="treeitem"]').length ?? 0).toBeGreaterThan(0);
  expect(shadow()!.querySelectorAll('[role="treeitem"]').length).toBeLessThan(100);
  const treeElement = shadow()!.querySelector<HTMLElement>('[role="tree"]')!;
  treeElement.focus();
  treeElement.dispatchEvent(new KeyboardEvent("keydown", { key: "End", bubbles: true, composed: true }));
  await expect.poll(() => Boolean(shadow()?.querySelector('[data-item-path="file-4999.txt"]'))).toBe(true);
  // The last of the 5,000 files is loaded and drawn, and the tree still mounts only a window of rows.
  expect(shadow()!.querySelectorAll('[role="treeitem"]').length).toBeLessThan(100);
  treeElement.dispatchEvent(new KeyboardEvent("keydown", { key: " ", ctrlKey: true, bubbles: true, composed: true }));
  await expect.poll(() => shadow()?.querySelector('[data-item-path="file-4999.txt"]')?.getAttribute("aria-selected")).toBe("true");
  const rowRect = shadow()!.querySelector<HTMLElement>('[data-item-path="file-4999.txt"]')!.getBoundingClientRect();
  const treeRect = treeElement.getBoundingClientRect();
  expect(rowRect.bottom).toBeLessThanOrEqual(treeRect.bottom);
  expect(rowRect.top).toBeGreaterThanOrEqual(treeRect.top);
});

it("draws v1's tree at the right edge, 216px wide, and lists the workspace", async () => {
  const { box } = mount(900);
  await expect.poll(() => treeOpen(box)).toBe(true);
  const rect = tree(box)!.getBoundingClientRect();
  expect(Math.round(rect.width)).toBe(FILES_TREE_WIDTH);
  expect(Math.round(rect.right)).toBe(Math.round(box.getBoundingClientRect().right));
  expect(tree(box)!.hasAttribute("inert")).toBe(false);
  expect(tree(box)!.getAttribute("aria-hidden")).toBe("false");
  await expect.poll(() => box.querySelector("[data-file-browser-panel]")).not.toBeNull();
  // The tree finished its first listing (v1 hides "Loading files…" once the root is listed).
  await expect.poll(() => box.textContent?.includes("Loading files")).toBe(false);
});

/** The controls a user can reach in the Files header row (the file header, then the tree's header), left to right. */
function headerRowControls(box: HTMLElement): HTMLElement[] {
  const headers = [
    box.querySelector<HTMLElement>("[data-files-viewer] > div:first-child"),
    box.querySelector<HTMLElement>("[data-files-tree] [data-surface-subheader]"),
  ].filter((el): el is HTMLElement => el !== null);
  return headers
    .flatMap((header) => [
      ...header.querySelectorAll<HTMLElement>('button, input, select, textarea, a[href], [tabindex]:not([tabindex="-1"])'),
    ])
    .filter(
      (el) =>
        !(el as HTMLButtonElement).disabled &&
        el.closest("[inert]") === null &&
        el.checkVisibility({ visibilityProperty: true }) &&
        el.getBoundingClientRect().width > 0,
    )
    .sort((a, b) => a.getBoundingClientRect().left - b.getBoundingClientRect().left);
}

it("puts the tree toggle at the right end of the Files header row, after the keyboard help, open or hidden", async () => {
  const { box } = mount(900, "files-toggle-order");
  await expect.poll(() => treeOpen(box)).toBe(true);
  await expect.poll(() => box.querySelector('[data-files-tree] button[aria-label="File keyboard shortcuts"]')).not.toBeNull();
  // Tree open: the toggle is the last control of the tree's header, right after the keyboard help.
  let controls = headerRowControls(box);
  expect(controls.at(-1)?.hasAttribute("data-files-tree-toggle")).toBe(true);
  expect(controls.at(-1)?.getAttribute("aria-label")).toBe("Hide file tree");
  expect(controls.at(-2)?.getAttribute("aria-label")).toBe("File keyboard shortcuts");
  expect(box.querySelector("[data-files-tree] [data-surface-subheader]")!.lastElementChild).toBe(toggle(box));
  expect(box.querySelectorAll("[data-files-tree-toggle]")).toHaveLength(1);

  // Tree hidden: one toggle, the last control of the file header.
  toggle(box)!.click();
  await expect.poll(() => treeOpen(box)).toBe(false);
  expect(box.querySelectorAll("[data-files-tree-toggle]")).toHaveLength(1);
  controls = headerRowControls(box);
  expect(controls.at(-1)).toBe(toggle(box));
  expect(toggle(box)!.getAttribute("aria-label")).toBe("Show file tree");
  expect(box.querySelector("[data-files-viewer] > div:first-child")!.lastElementChild).toBe(toggle(box));

  // The keyboard help still opens from the tree's header.
  toggle(box)!.click();
  await expect.poll(() => treeOpen(box)).toBe(true);
  box.querySelector<HTMLButtonElement>('[data-files-tree] button[aria-label="File keyboard shortcuts"]')!.click();
  await expect.poll(() => document.querySelector('dl[aria-label="File shortcuts"]')).not.toBeNull();
});

it("keeps focus on the tree toggle when it hides or shows the tree, by click or Mod+\\", async () => {
  const { box } = mount(900, "files-toggle-focus");
  await expect.poll(() => treeOpen(box)).toBe(true);
  const focusedToggle = () => document.activeElement?.hasAttribute("data-files-tree-toggle") === true;
  toggle(box)!.focus();
  toggle(box)!.click();
  await expect.poll(() => treeOpen(box)).toBe(false);
  await expect.poll(focusedToggle).toBe(true);
  toggle(box)!.click();
  await expect.poll(() => treeOpen(box)).toBe(true);
  await expect.poll(focusedToggle).toBe(true);
  // The same from the keyboard shortcut while the toggle has focus.
  toggle(box)!.dispatchEvent(new KeyboardEvent("keydown", { key: "\\", code: "Backslash", ctrlKey: true, bubbles: true, cancelable: true }));
  await expect.poll(() => treeOpen(box)).toBe(false);
  await expect.poll(focusedToggle).toBe(true);
  toggle(box)!.dispatchEvent(new KeyboardEvent("keydown", { key: "\\", code: "Backslash", ctrlKey: true, bubbles: true, cancelable: true }));
  await expect.poll(() => treeOpen(box)).toBe(true);
  await expect.poll(focusedToggle).toBe(true);
});

it("folds the tree below 480px while keeping it mounted+inert and keeps a manual choice per tab", async () => {
  const narrow = mount(460, "files-narrow");
  await expect.poll(() => pressed(narrow.box)).toBe("false");
  // Tree stays mounted in the DOM but visually collapsed, inert, and aria-hidden.
  expect(tree(narrow.box)).not.toBeNull();
  expect(treeOpen(narrow.box)).toBe(false);
  expect(tree(narrow.box)!.hasAttribute("inert")).toBe(true);
  expect(tree(narrow.box)!.getAttribute("aria-hidden")).toBe("true");
  expect(Math.round(tree(narrow.box)!.getBoundingClientRect().width)).toBe(0);

  const panelBefore = narrow.box.querySelector("[data-file-browser-panel]");
  expect(panelBefore).not.toBeNull();

  toggle(narrow.box)!.click();
  await expect.poll(() => treeOpen(narrow.box)).toBe(true);
  expect(tree(narrow.box)!.hasAttribute("inert")).toBe(false);
  expect(tree(narrow.box)!.getAttribute("aria-hidden")).toBe("false");
  expect(Math.round(tree(narrow.box)!.getBoundingClientRect().width)).toBe(FILES_TREE_WIDTH);
  // Same FileBrowserPanel instance stays mounted across collapse -> expand.
  expect(narrow.box.querySelector("[data-file-browser-panel]")).toBe(panelBefore);

  // Another tab of the same width still follows the width rule; the first keeps its choice.
  narrow.render("files-other");
  await expect.poll(() => pressed(narrow.box)).toBe("false");
  expect(treeOpen(narrow.box)).toBe(false);
  expect(tree(narrow.box)!.hasAttribute("inert")).toBe(true);
  narrow.render("files-narrow");
  await expect.poll(() => treeOpen(narrow.box)).toBe(true);
  toggle(narrow.box)!.click();
  await expect.poll(() => treeOpen(narrow.box)).toBe(false);
  expect(tree(narrow.box)!.hasAttribute("inert")).toBe(true);
});

it("keeps each thread's Files tab apart: a fold choice in one thread does not reach another", async () => {
  const box = document.createElement("div");
  box.style.cssText = "display:flex;width:1100px;height:600px";
  document.body.append(box);
  const root = createRoot(box);
  const client = new HostClient(new FakeHost(demoWorld(), {}), { outbox: memoryStorage(), cache: null, demo: "test" });
  const store = useRightPanelStore.getState();
  const [a, b] = [rightPanelThreadRef("p3f-a"), rightPanelThreadRef("p3f-b")];
  for (const ref of [a, b]) {
    store.open(ref, "files");
    store.setMaximized(ref, true);
  }
  const show = (threadId: string, cwd: string) =>
    root.render(
      <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
        <V1Boundary style={{ display: "flex", flex: "1 1 0%", height: "100%", minWidth: 0, ["--workspace-topbar-height" as string]: "40px" }}>
          <V1ThreadRightPanel threadId={threadId} cwd={cwd} container={box} />
        </V1Boundary>
      </HostProvider>,
    );
  cleanups.push(() => {
    root.unmount();
    box.remove();
    client.close();
    for (const ref of [a, b]) useRightPanelStore.getState().removeThread(ref);
  });
  show("p3f-a", "/demo/a");
  await expect.poll(() => treeOpen(box)).toBe(true);
  toggle(box)!.click();
  await expect.poll(() => treeOpen(box)).toBe(false);
  expect(tree(box)!.hasAttribute("inert")).toBe(true);
  show("p3f-b", "/demo/b");
  await expect.poll(() => box.querySelector("[data-file-browser-panel]")?.getAttribute("data-file-browser-panel")).toContain("/demo/b");
  expect(treeOpen(box)).toBe(true);
  show("p3f-a", "/demo/a");
  await expect.poll(() => pressed(box)).toBe("false");
});

/** A host that answers only the Files frames, scripted per test. */
class ScriptedHost implements Transport {
  readonly state = "open" as const;
  private cbs = new Set<(frame: HostFrame) => void>();
  failRoot = false;
  failDirectories = new Set<string>();
  failAbsoluteDirectories = false;
  refuseWatch = false;
  threadScope = false;
  writeFrames: Array<Extract<ClientFrame, { type: "workspace_write_file" }>> = [];
  createFrames: Array<Extract<ClientFrame, { type: "workspace_create_directory" }>> = [];
  entries: Array<{ path: string; kind: "file" | "directory" }> = [{ path: "a.txt", kind: "file" }];
  entriesByCwd = new Map<string, Array<{ path: string; kind: "file" | "directory" }>>();
  listFrames: Array<Extract<ClientFrame, { type: "workspace_list_entries" }>> = [];
  files = new Map<string, string>();
  fileErrors = new Map<string, { code: string; reason: string; message: string }>();
  reads: string[] = [];
  writes: Array<{ path: string; contents: string }> = [];
  assets: string[] = [];
  /** A served URL per asset path (a Vite-served fixture); others get a token URL nothing serves. */
  assetUrls = new Map<string, string>();
  /** What `workspace_git_status` answers, and how often it was asked. */
  gitStatus: Array<{ path: string; status: string }> = [];
  gitStatusAsked = 0;
  /** While set, git status answers wait here (a slow git) until released. */
  gitStatusHeld: Array<() => void> | null = null;
  subId: string | null = null;
  /** Every live watch subscription (the tree's and the open file's folder). */
  subIds = new Set<string>();
  /** The host reports a change in `directories` to every subscription. */
  changed(directories: string[]) {
    for (const subId of this.subIds) this.emit({ type: "workspace_changed", subId, directories });
  }
  send(frame: ClientFrame) {
    queueMicrotask(() => this.answer(frame));
  }
  emit(frame: HostFrame) {
    for (const cb of this.cbs) cb(frame);
  }
  private answer(frame: ClientFrame) {
    if (frame.type === "subscribe_host_status") {
      this.emit({ type: "host_status", subId: frame.subId, ...(this.threadScope ? { workspaceFilesThreadScope: true } : {}) } as HostFrame);
    } else if (frame.type === "workspace_list_entries") {
      this.listFrames.push(frame);
      const entries = this.entriesByCwd.get(frame.cwd) ?? this.entries;
      const directoryPath = frame.directoryPath ?? "";
      this.emit(
        this.failRoot && directoryPath === ""
          ? { type: "command_result", reqId: frame.reqId, ok: false, error: { code: "not_found", reason: "workspace_root_not_found", message: "Workspace root does not exist", retryable: false } }
          : this.failDirectories.has(directoryPath) || (this.failAbsoluteDirectories && directoryPath.startsWith("/"))
            ? { type: "command_result", reqId: frame.reqId, ok: false, error: { code: "not_found", reason: "outside_workspace", message: "Outside workspace", retryable: false } }
            : { type: "command_result", reqId: frame.reqId, ok: true, value: { workspaceListing: { entries, truncated: false } } },
      );
    } else if (frame.type === "workspace_read_file") {
      const file = this.files.get(frame.relativePath);
      const customError = this.fileErrors.get(frame.relativePath);
      this.reads.push(frame.relativePath);
      this.emit(
        customError !== undefined
          ? { type: "command_result", reqId: frame.reqId, ok: false, error: { ...customError as Omit<import("../host/wire.ts").CommandError, "retryable">, retryable: false } }
          : file === undefined
            ? { type: "command_result", reqId: frame.reqId, ok: false, error: { code: "internal", reason: "operation_failed", message: "The file operation failed.", retryable: false } }
            : {
                type: "command_result",
                reqId: frame.reqId,
                ok: true,
                value: {
                  workspaceFile: {
                    relativePath: frame.relativePath,
                    contents: file,
                    byteLength: file.length,
                    truncated: false,
                    version: "v1",
                    textFormat: { encoding: "utf-8", lineEnding: "lf", hasBom: false } as unknown as import("@goat2/contracts-rs").WorkspaceTextFormat,
                  },
                },
              },
      );
    } else if (frame.type === "workspace_write_file") {
      this.writeFrames.push(frame);
      this.writes.push({ path: frame.relativePath, contents: frame.contents });
      this.files.set(frame.relativePath, frame.contents);
      this.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { workspaceFileWritten: { relativePath: frame.relativePath, version: "v" + (this.writes.length + 1) } } });
    } else if (frame.type === "workspace_create_directory") {
      // New folder: the host refuses a taken name and otherwise lists the folder from then on.
      this.createFrames.push(frame);
      if (this.entries.some((entry) => entry.path === frame.relativePath)) {
        this.emit({ type: "command_result", reqId: frame.reqId, ok: false, error: { code: "conflict", reason: "already_exists", message: "A file or folder with this name already exists.", retryable: false } });
      } else {
        this.entries = [...this.entries, { path: frame.relativePath, kind: "directory" }];
        this.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { workspaceDirectoryCreated: { relativePath: frame.relativePath } } });
      }
    } else if (frame.type === "workspace_asset_url") {
      this.assets.push(frame.relativePath);
      const relativeUrl = this.assetUrls.get(frame.relativePath) ?? "/api/assets/t0k3n/" + frame.relativePath;
      this.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { assetUrl: { relativeUrl, expiresAt: Date.now() + 3_600_000 } } });
    } else if (frame.type === "workspace_git_status") {
      this.gitStatusAsked++;
      const answer = () =>
        this.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { workspaceGitStatus: { entries: this.gitStatus, truncated: false } } } as HostFrame);
      if (this.gitStatusHeld) this.gitStatusHeld.push(answer);
      else answer();
    } else if (frame.type === "subscribe_workspace") {
      this.subId = frame.subId;
      this.subIds.add(frame.subId);
      this.emit({ type: "workspace_watching", subId: frame.subId, directories: frame.directories, ...(this.refuseWatch ? { failed: [""] } : {}) });
    }
  }
  onFrame(cb: (frame: HostFrame) => void) {
    this.cbs.add(cb);
    return () => this.cbs.delete(cb);
  }
  onState(_cb: (state: ConnectionState) => void) {
    return () => {};
  }
  close() {}
}

type OpenAt = { initialPath?: string; initialLine?: number; initialRevealId?: number; visible?: boolean };

function mountScripted(host: ScriptedHost, openAt: OpenAt = {}) {
  const box = document.createElement("div");
  box.style.cssText = "display:flex;width:900px;height:500px";
  document.body.append(box);
  const root = createRoot(box);
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "test" });
  const render = (at: OpenAt) =>
    root.render(
      <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
        <V1Boundary style={{ display: "flex", flex: "1 1 0%", height: "100%", minWidth: 0 }}>
          <V1FilesSurface cwd="/w" surfaceId="scripted" threadRef={threadRef} {...at} />
        </V1Boundary>
      </HostProvider>,
    );
  render(openAt);
  cleanups.push(() => {
    root.unmount();
    box.remove();
  });
  return Object.assign(box, { rerender: render });
}

it("reads the root again when the host reports it changed after a failed read", async () => {
  const host = new ScriptedHost();
  host.failRoot = true;
  const box = mountScripted(host);
  await expect.poll(() => box.textContent?.includes("Workspace root does not exist")).toBe(true);
  host.failRoot = false;
  host.emit({ type: "workspace_changed", subId: host.subId!, directories: [""] });
  await expect.poll(() => box.textContent?.includes("Workspace root does not exist")).toBe(false);
});

it("says when live updates are refused, and Refresh subscribes again", async () => {
  const host = new ScriptedHost();
  host.refuseWatch = true;
  const box = mountScripted(host);
  await expect.poll(() => box.textContent?.includes("Live updates stopped: could not watch the workspace root")).toBe(true);
  host.refuseWatch = false;
  const retry = [...box.querySelectorAll("button")].find((b) => b.textContent?.includes("Live updates stopped"))!;
  retry.click();
  await expect.poll(() => box.textContent?.includes("Live updates stopped")).toBe(false);
});

/** The text of an element including the shadow roots inside it (v1's source view draws with Pierre's diff component). */
function deepText(el: Element | ShadowRoot | null): string {
  if (!el) return "";
  let text = el.textContent ?? "";
  for (const child of el.querySelectorAll("*")) if (child.shadowRoot) text += deepText(child.shadowRoot);
  return text;
}

/** Clicks the tree row for path `name` (v1's tree draws its rows in Pierre's shadow root). */
function clickRow(box: HTMLElement, name: string): boolean {
  const roots: Array<ParentNode> = [box];
  for (const el of box.querySelectorAll("*")) if (el.shadowRoot) roots.push(el.shadowRoot);
  for (const root of roots) {
    for (const el of root.querySelectorAll<HTMLElement>("[data-item-path]")) {
      if (el.getAttribute("data-item-path") === name) {
        el.click();
        return true;
      }
    }
  }
  return false;
}

it("opens a picked file in v1's viewer: Markdown rendered from the host's read, an image through a host asset URL", async () => {
  const host = new ScriptedHost();
  host.entries = [
    { path: "README.md", kind: "file" },
    { path: "logo.png", kind: "file" },
  ];
  host.files.set("README.md", "# Hello from S14\n\nSome *text*.\n");
  const box = mountScripted(host);
  await expect.poll(() => clickRow(box, "README.md")).toBe(true);
  await expect.poll(() => host.reads).toContain("README.md");
  const viewer = () => box.querySelector<HTMLElement>("[data-files-file]");
  await expect.poll(() => deepText(viewer()), { timeout: 10_000 }).toContain("Hello from S14");
  expect(box.textContent).not.toContain("Planned");
  const header = viewer()!.querySelector<HTMLElement>("[data-surface-subheader]")!;
  expect(header.querySelector("[data-files-root-switcher]")).not.toBeNull();
  expect(header.querySelectorAll("[data-current-file-crumb=true]")).toHaveLength(1);
  expect(header.querySelector("[data-file-breadcrumbs]")?.textContent).toBe("README.md");
  const search = tree(box)!.querySelector<HTMLInputElement>('[role="searchbox"]')!;
  expect(search.clientWidth).toBeGreaterThan(130);
  for (const width of [720, 520, 480, 320]) {
    box.style.width = width + "px";
    await expect.poll(() => box.getBoundingClientRect().width).toBe(width);
    if (width === 320) {
      await expect.poll(() => treeOpen(box)).toBe(false);
      toggle(box)!.focus();
      toggle(box)!.click();
      await expect.poll(() => document.activeElement === toggle(box)).toBe(true);
    }
    await expect.poll(() => treeOpen(box)).toBe(true);
    if (width >= 480) {
      await expect.poll(() => header.scrollWidth).toBe(header.clientWidth);
      const tools = viewer()!.querySelector<HTMLElement>(".goat2-md-toolbar")!;
      await expect.poll(() => tools.scrollWidth).toBe(tools.clientWidth);
    }
    expect(header.getBoundingClientRect().height).toBeLessThanOrEqual(38);
    expect(viewer()!.scrollWidth).toBe(viewer()!.clientWidth);
    expect(viewer()!.querySelector(".goat2-md-toolbar")?.clientHeight).toBeLessThanOrEqual(32);
  }
  box.style.width = "900px";
  // Every image source the viewer sets (the test host serves no bytes, so v1 then shows its own load error).
  const sources: string[] = [];
  const observer = new MutationObserver(() => {
    for (const img of box.querySelectorAll("img")) sources.push(img.getAttribute("src") ?? "");
  });
  observer.observe(box, { subtree: true, childList: true, attributes: true, attributeFilter: ["src"] });
  cleanups.push(() => observer.disconnect());
  await expect.poll(() => clickRow(box, "logo.png")).toBe(true);
  await expect.poll(() => host.assets).toContain("logo.png");
  // Absolute in the workspace for v1, workspace-relative to the host's asset rules.
  expect(host.assets).toContain("logo.png");
  await expect
    .poll(() => sources.some((src) => src.includes("/api/assets/t0k3n/logo.png")), { timeout: 10_000 })
    .toBe(true);
});

/** The line v1's viewer marks as revealed (data-file-link-reveal on the line row, inside Pierre's shadow root). */
function revealedLine(box: HTMLElement): string | null {
  const roots: Array<ParentNode> = [box];
  for (let i = 0; i < roots.length; i++) {
    for (const el of roots[i]!.querySelectorAll("*")) if (el.shadowRoot) roots.push(el.shadowRoot);
  }
  for (const root of roots) {
    const row = root.querySelector<HTMLElement>("[data-line][data-file-link-reveal]");
    if (row) return row.getAttribute("data-line");
  }
  return null;
}

it("opens a file link at its line, and a new line on the same file reveals it without reading again", async () => {
  const host = new ScriptedHost();
  host.entries = [{ path: "src", kind: "directory" }];
  host.files.set("src/app.ts", "const one = 1;\nconst two = 2;\nconst three = 3;\nconst four = 4;\n");
  const box = mountScripted(host, { initialPath: "src/app.ts", initialLine: 2, initialRevealId: 1 });
  await expect.poll(() => revealedLine(box), { timeout: 10_000 }).toBe("2");
  expect(host.reads).toEqual(["src/app.ts"]);
  box.rerender({ initialPath: "src/app.ts", initialLine: 4, initialRevealId: 2 });
  await expect.poll(() => revealedLine(box), { timeout: 10_000 }).toBe("4");
  expect(host.reads).toEqual(["src/app.ts"]);
});

it("drags the selected breadcrumb using the canonical local workspace path", async () => {
  const previous = Object.getOwnPropertyDescriptor(window, "goat2Desktop");
  const dragged: string[] = [];
  Object.defineProperty(window, "goat2Desktop", {
    configurable: true,
    value: { startFileDrag: async (path: string) => { dragged.push(path); return true; } },
  });
  cleanups.push(() => {
    if (previous) Object.defineProperty(window, "goat2Desktop", previous);
    else Reflect.deleteProperty(window, "goat2Desktop");
  });
  const host = new ScriptedHost();
  host.files.set("docs/README.md", "# Notes");
  const box = mountScripted(host, { initialPath: "docs/README.md" });
  const handle = () => box.querySelector<HTMLElement>('[data-current-file-crumb=true] [data-files-drag-handle]');
  await expect.poll(() => handle()?.textContent).toBe("README.md");
  expect(handle()!.draggable).toBe(true);
  handle()!.dispatchEvent(new DragEvent("dragstart", { bubbles: true, cancelable: true }));
  expect(dragged).toEqual(["/w/docs/README.md"]);
  expect(box.querySelectorAll("[data-files-drag-handle]")).toHaveLength(1);
});

it("opens a PDF in v1's PDF viewer from the host's asset URL (S14)", async () => {
  const host = new ScriptedHost();
  host.entries = [{ path: "docs", kind: "directory" }];
  host.assetUrls.set("docs/mixed.pdf", mixedPdfUrl);
  const box = mountScripted(host, { initialPath: "docs/mixed.pdf" });
  await expect.poll(() => host.assets).toContain("docs/mixed.pdf");
  const viewer = () => box.querySelector<HTMLElement>("[data-files-file]");
  // PDF.js renders the first page's text layer from the real file.
  await expect.poll(() => deepText(viewer()), { timeout: 20_000 }).toContain("First page. Search needle");
  expect(deepText(viewer())).not.toContain("not available");
  expect(viewer()?.querySelector("canvas")).not.toBeNull();
  const toolbar = viewer()!.querySelector<HTMLElement>('[aria-label="PDF controls"]')!;
  expect(toolbar.querySelector('[aria-label="Save file"]')).not.toBeNull();
  expect(viewer()!.querySelectorAll('[aria-label="Save file"]')).toHaveLength(1);
  expect(viewer()!.querySelector("[data-file-breadcrumbs]")?.textContent).toBe("docsmixed.pdf");
});

it("rereads the open file when its folder changes on disk (S14)", async () => {
  const host = new ScriptedHost();
  host.entries = [{ path: "notes", kind: "directory" }];
  host.files.set("notes/today.md", "first version of the note\n");
  const box = mountScripted(host, { initialPath: "notes/today.md" });
  const viewer = () => box.querySelector<HTMLElement>("[data-files-file]");
  await expect.poll(() => deepText(viewer()), { timeout: 10_000 }).toContain("first version");
  await expect.poll(() => host.subIds.size).toBeGreaterThan(1);
  const readsBefore = host.reads.filter((path) => path === "notes/today.md").length;
  host.files.set("notes/today.md", "second version from disk\n");
  host.changed(["notes"]);
  host.changed(["notes"]);
  await expect.poll(() => deepText(viewer()), { timeout: 10_000 }).toContain("second version from disk");
  // A burst of change events rereads once.
  expect(host.reads.filter((path) => path === "notes/today.md").length).toBe(readsBefore + 1);
});

/** A tree row's attribute (Pierre draws rows in its shadow root). */
function rowAttribute(box: HTMLElement, path: string, name: string): string | null {
  const roots: Array<ParentNode> = [box];
  for (let i = 0; i < roots.length; i++) {
    for (const el of roots[i]!.querySelectorAll("*")) if (el.shadowRoot) roots.push(el.shadowRoot);
  }
  for (const root of roots) {
    for (const el of root.querySelectorAll<HTMLElement>("[data-item-path]")) {
      if (el.getAttribute("data-item-path") === path) return el.getAttribute(name);
    }
  }
  return null;
}

it("colours the tree with the host's git status and follows changes (S14 git colours)", async () => {
  const host = new ScriptedHost();
  host.entries = [
    { path: "a.txt", kind: "file" },
    { path: "b.txt", kind: "file" },
    { path: "src", kind: "directory" },
  ];
  host.gitStatus = [
    { path: "a.txt", status: "modified" },
    { path: "b.txt", status: "untracked" },
    { path: "src/new.rs", status: "added" },
  ];
  const box = mountScripted(host);
  await expect.poll(() => rowAttribute(box, "a.txt", "data-item-git-status"), { timeout: 10_000 }).toBe("modified");
  expect(rowAttribute(box, "b.txt", "data-item-git-status")).toBe("untracked");
  // A change inside a folded folder marks the folder.
  expect(rowAttribute(box, "src/", "data-item-contains-git-change")).toBe("true");
  // a.txt is committed: the next change event asks again and the colour goes; a burst asks once.
  const asked = host.gitStatusAsked;
  host.gitStatus = [{ path: "b.txt", status: "untracked" }];
  host.changed([""]);
  host.changed([""]);
  await expect.poll(() => rowAttribute(box, "a.txt", "data-item-git-status"), { timeout: 10_000 }).toBe(null);
  expect(host.gitStatusAsked).toBe(asked + 1);
  expect(rowAttribute(box, "b.txt", "data-item-git-status")).toBe("untracked");
});

it("shows one file tree: v1's explorer beside an open file stays off (owner decision, S14)", async () => {
  localStorage.setItem("goat.fileExplorerOpen", "true");
  const host = new ScriptedHost();
  host.entries = [{ path: "README.md", kind: "file" }];
  host.files.set("README.md", "# One tree\n");
  const box = mountScripted(host, { initialPath: "README.md" });
  const viewer = () => box.querySelector<HTMLElement>("[data-files-file]");
  await expect.poll(() => deepText(viewer()), { timeout: 10_000 }).toContain("One tree");
  expect(box.querySelectorAll("[data-file-browser-panel]").length).toBe(1);
  expect(viewer()?.querySelector("[data-file-browser-panel]")).toBeNull();
  const labels = [...box.querySelectorAll("button")].map((b) => b.getAttribute("aria-label") ?? b.textContent ?? "");
  expect(labels.some((label) => /file explorer/i.test(label))).toBe(false);
});

it("asks the host for git status one request at a time (lane C review)", async () => {
  const host = new ScriptedHost();
  host.entries = [{ path: "a.txt", kind: "file" }];
  host.gitStatusHeld = [];
  const box = mountScripted(host);
  await expect.poll(() => host.gitStatusAsked).toBe(1);
  await expect.poll(() => host.subIds.size).toBeGreaterThan(0);
  // Changes while git is still answering: nothing more is sent until that answer comes.
  host.changed([""]);
  await new Promise((resolve) => setTimeout(resolve, 500));
  host.changed([""]);
  await new Promise((resolve) => setTimeout(resolve, 500));
  expect(host.gitStatusAsked).toBe(1);
  // The answer arrives: one more ask covers the changes, and its answer colours the tree.
  host.gitStatus = [{ path: "a.txt", status: "modified" }];
  const held = host.gitStatusHeld.splice(0);
  host.gitStatusHeld = null;
  for (const answer of held) answer();
  await expect.poll(() => host.gitStatusAsked).toBe(2);
  await expect.poll(() => rowAttribute(box, "a.txt", "data-item-git-status"), { timeout: 10_000 }).toBe("modified");
  await new Promise((resolve) => setTimeout(resolve, 500));
  expect(host.gitStatusAsked).toBe(2);
});

/** The editor inside v1's viewer (Pierre draws it in a shadow root). */
function findEditor(root: ParentNode | null): HTMLElement | null {
  if (!root) return null;
  const hit = root.querySelector<HTMLElement>("[contenteditable='true']");
  if (hit) return hit;
  for (const el of root.querySelectorAll("*")) {
    const found = el.shadowRoot ? findEditor(el.shadowRoot) : null;
    if (found) return found;
  }
  return null;
}

function deepActiveElement(): Element | null {
  let active: Element | null = document.activeElement;
  while (active?.shadowRoot?.activeElement) active = active.shadowRoot.activeElement;
  return active;
}

it.each([false, true])("saves a thread file with capability %s", async (supported) => {
  const { page, userEvent } = await import("vitest/browser");
  const host = new ScriptedHost();
  host.threadScope = supported;
  host.files.set("a.txt", "Original\n");
  const box = mountScripted(host, { initialPath: "a.txt" });
  const viewer = () => box.querySelector<HTMLElement>("[data-files-file]");
  await expect.element(page.getByRole("treeitem", { name: "a.txt" })).toBeVisible();
  await expect.poll(() => findEditor(viewer()) !== null, { timeout: 10_000 }).toBe(true);
  await page.getByRole("textbox", { name: "a.txt" }).click();
  await userEvent.keyboard("{End}x");
  await expect.poll(() => host.writeFrames.length, { timeout: 10_000 }).toBeGreaterThan(0);
  expect(host.writeFrames[0]?.threadId).toBe(threadRef.threadId);
  expect(host.writeFrames[0]).not.toHaveProperty("machine");
});

it("keeps typing in the viewer: an edit stays focused through autosave and every key is saved (S14 f1)", async () => {
  const { page, userEvent } = await import("vitest/browser");
  const host = new ScriptedHost();
  host.entries = [{ path: "docs", kind: "directory" }];
  host.files.set("docs/notes.md", "# Notes\n");
  const box = mountScripted(host, { initialPath: "docs/notes.md" });
  const viewer = () => box.querySelector<HTMLElement>("[data-files-file]");
  await expect.poll(() => findEditor(viewer()) !== null, { timeout: 10_000 }).toBe(true);
  await page.elementLocator(viewer()!).getByRole("textbox").click();
  await userEvent.keyboard("{End}x");
  // v1's unsaved-edit atom must reach the viewer; otherwise each key looks like a change on disk, the editor is
  // detached while Markdown highlights again, and focus falls to the page (Dev S14 on 9c54a0d).
  await expect.poll(() => deepActiveElement() === findEditor(viewer()), { timeout: 2_000 }).toBe(true);
  await expect.poll(() => host.writes.length, { timeout: 10_000 }).toBeGreaterThan(0);
  await userEvent.keyboard("yz");
  expect(deepActiveElement()).toBe(findEditor(viewer()));
  await expect.poll(() => host.writes.at(-1)?.contents ?? "", { timeout: 10_000 }).toContain("xyz");
});

it("refreshes FileBrowserPanel when workspaceMutationId bumps via notifyWorkspaceMutation", async () => {
  const host = new ScriptedHost();
  host.entries = [{ path: "initial.txt", kind: "file" }];
  const box = mountScripted(host);
  await expect.poll(() => rowAttribute(box, "initial.txt", "data-item-path"), { timeout: 10_000 }).toBe("initial.txt");
  expect(rowAttribute(box, "created.txt", "data-item-path")).toBeNull();

  host.entries = [
    { path: "initial.txt", kind: "file" },
    { path: "created.txt", kind: "file" },
  ];
  notifyWorkspaceMutation("/w");
  await expect.poll(() => rowAttribute(box, "created.txt", "data-item-path"), { timeout: 10_000 }).toBe("created.txt");
});

it("toggles the file tree on Mod+\\ only when focus is inside the visible Files surface and lets global Mod+\\ pass through otherwise", async () => {
  const host = new ScriptedHost();
  host.entries = [{ path: "a.txt", kind: "file" }];
  const box = mountScripted(host, { visible: true });
  await expect.poll(() => treeOpen(box)).toBe(true);
  const panel = box.querySelector("[data-file-browser-panel]");
  expect(panel).not.toBeNull();

  // Focus OUTSIDE the Files surface (e.g., an external composer): Mod+\ must NOT hijack global right-panel toggle
  const externalInput = document.createElement("input");
  document.body.append(externalInput);
  try {
    externalInput.focus();
    const outsideEvent = new KeyboardEvent("keydown", {
      key: "\\",
      code: "Backslash",
      metaKey: true,
      bubbles: true,
      cancelable: true,
    });
    externalInput.dispatchEvent(outsideEvent);
    expect(outsideEvent.defaultPrevented).toBe(false);
    expect(treeOpen(box)).toBe(true);
  } finally {
    externalInput.remove();
  }

  // Focus INSIDE the Files surface: Cmd+\ toggles the tree even when Korean/CJK IME is composing
  const surfaceRoot = box.querySelector<HTMLElement>("[data-files-surface]")!;
  surfaceRoot.focus();
  const imeEvent = new KeyboardEvent("keydown", {
    key: "\\",
    code: "Backslash",
    metaKey: true,
    bubbles: true,
    cancelable: true,
    isComposing: true,
  });
  surfaceRoot.dispatchEvent(imeEvent);
  expect(imeEvent.defaultPrevented).toBe(true);
  await expect.poll(() => treeOpen(box)).toBe(false);

  // Cmd+\ again re-opens the tree
  const cmdReopen = new KeyboardEvent("keydown", {
    key: "\\",
    code: "Backslash",
    metaKey: true,
    bubbles: true,
    cancelable: true,
  });
  surfaceRoot.dispatchEvent(cmdReopen);
  expect(cmdReopen.defaultPrevented).toBe(true);
  await expect.poll(() => treeOpen(box)).toBe(true);

  // Cmd+\ inside the Files surface collapses the tree (keeping it mounted + inert)
  const cmdClose = new KeyboardEvent("keydown", {
    key: "\\",
    code: "Backslash",
    metaKey: true,
    bubbles: true,
    cancelable: true,
  });
  surfaceRoot.dispatchEvent(cmdClose);
  expect(cmdClose.defaultPrevented).toBe(true);
  await expect.poll(() => treeOpen(box)).toBe(false);
  expect(tree(box)!.hasAttribute("inert")).toBe(true);
  expect(box.querySelector("[data-file-browser-panel]")).toBe(panel);

  // Ctrl+\ inside the Files surface reopens the tree
  surfaceRoot.focus();
  const ctrlOpen = new KeyboardEvent("keydown", {
    key: "\\",
    code: "Backslash",
    ctrlKey: true,
    bubbles: true,
    cancelable: true,
  });
  surfaceRoot.dispatchEvent(ctrlOpen);
  expect(ctrlOpen.defaultPrevented).toBe(true);
  await expect.poll(() => treeOpen(box)).toBe(true);
  expect(tree(box)!.hasAttribute("inert")).toBe(false);

  // When surface is not visible, Mod+\ is ignored even when dispatched on the root
  box.rerender({ visible: false });
  await new Promise((resolve) => setTimeout(resolve, 50));
  const hiddenEvent = new KeyboardEvent("keydown", {
    key: "\\",
    code: "Backslash",
    metaKey: true,
    bubbles: true,
    cancelable: true,
  });
  surfaceRoot.dispatchEvent(hiddenEvent);
  expect(hiddenEvent.defaultPrevented).toBe(false);
  expect(treeOpen(box)).toBe(true);
});

it("opens outside-repo folders without threadId, opens their files in the viewer, and maps file errors clearly", async () => {
  const folder = "/Users/jun/.codex/skills/aside-jun";
  const fileInFolder = `${folder}/SKILL.md`;
  const missingFile = "/Users/jun/.codex/skills/missing.md";
  const host = new ScriptedHost();
  host.entries = [{ path: "README.md", kind: "file" }];
  host.entriesByCwd.set(folder, [{ path: "SKILL.md", kind: "file" }]);
  host.fileErrors.set(folder, {
    code: "failed_precondition",
    reason: "path_not_file",
    message: "The path is not a file.",
  });
  host.fileErrors.set(missingFile, {
    code: "not_found",
    reason: "deleted_on_disk",
    message: "Not found.",
  });
  host.files.set(fileInFolder, "# Aside Skill Docs\n");

  const box = mountScripted(host, { initialPath: folder, initialRevealId: 1 });
  await expect
    .poll(() => host.listFrames.some((f) => f.cwd === folder), { timeout: 10_000 })
    .toBe(true);
  const hostFolderList = host.listFrames.find((f) => f.cwd === folder)!;
  expect(hostFolderList.threadId).toBeUndefined();
  expect(hostFolderList.directoryPath).toBe("");

  await expect.poll(() => clickRow(box, "SKILL.md"), { timeout: 10_000 }).toBe(true);
  await expect.poll(() => host.reads, { timeout: 10_000 }).toContain(fileInFolder);
  const viewer = () => box.querySelector<HTMLElement>("[data-files-file]");
  await expect.poll(() => deepText(viewer()), { timeout: 10_000 }).toContain("Aside Skill Docs");

  // Missing outside-repo file shows a clear human message, never the generic read text or raw tag.
  box.rerender({ initialPath: missingFile, initialRevealId: 2 });
  await expect
    .poll(() => viewer()?.textContent?.includes("This file does not exist on this computer."), {
      timeout: 10_000,
    })
    .toBe(true);
  expect(viewer()?.textContent).not.toContain("Failed to read workspace file");
  expect(viewer()?.textContent).not.toContain("deleted_on_disk");
});

it("defaults writable Markdown files to Live WYSIWYG, switches Edit/Preview/Source, and falls back to Preview for read-only host Markdown", async () => {
  const { userEvent } = await import("vitest/browser");
  const host = new ScriptedHost();
  const hostMd = "/host/docs/readonly.md";
  host.entries = [{ path: "docs", kind: "directory" }];
  host.files.set(
    "docs/spec.md",
    "---\ntitle: Spec\n---\n\n# Live Spec\n\n- [ ] Check default mode\n",
  );
  host.files.set(hostMd, "# Read-only Host Doc\n");

  const box = mountScripted(host, { initialPath: "docs/spec.md" });
  const viewer = () => box.querySelector<HTMLElement>("[data-files-file]");

  // Writable .md defaults directly to Live WYSIWYG with Edit active in the 3-way switcher.
  await expect
    .poll(() => Boolean(viewer()?.querySelector("[data-file-markdown-wysiwyg]")), { timeout: 10_000 })
    .toBe(true);
  const wysiwygBtn = () => viewer()?.querySelector<HTMLButtonElement>('[data-markdown-mode-btn="wysiwyg"]');
  const previewBtn = () => viewer()?.querySelector<HTMLButtonElement>('[data-markdown-mode-btn="preview"]');
  const sourceBtn = () => viewer()?.querySelector<HTMLButtonElement>('[data-markdown-mode-btn="source"]');
  await expect.poll(() => wysiwygBtn()?.getAttribute("aria-pressed"), { timeout: 10_000 }).toBe("true");
  expect(wysiwygBtn()?.disabled).toBe(false);

  // Switch to Preview.
  await userEvent.click(previewBtn()!);
  await expect.poll(() => previewBtn()?.getAttribute("aria-pressed")).toBe("true");
  expect(viewer()?.querySelector("[data-file-markdown-wysiwyg]")).toBeNull();
  expect(deepText(viewer())).toContain("Live Spec");

  // Switch to Source.
  await userEvent.click(sourceBtn()!);
  await expect.poll(() => sourceBtn()?.getAttribute("aria-pressed")).toBe("true");
  await expect.poll(() => findEditor(viewer()) !== null, { timeout: 10_000 }).toBe(true);

  // Switch back to Live WYSIWYG.
  await userEvent.click(wysiwygBtn()!);
  await expect
    .poll(() => Boolean(viewer()?.querySelector("[data-file-markdown-wysiwyg]")), { timeout: 10_000 })
    .toBe(true);
  expect(wysiwygBtn()?.getAttribute("aria-pressed")).toBe("true");

  // Read-only host .md falls back to Preview with Edit disabled.
  box.rerender({ initialPath: hostMd, initialRevealId: 2 });
  await expect.poll(() => deepText(viewer()), { timeout: 10_000 }).toContain("Read-only Host Doc");
  expect(viewer()?.querySelector("[data-file-markdown-wysiwyg]")).toBeNull();
  expect(wysiwygBtn()?.disabled).toBe(true);
  expect(previewBtn()?.getAttribute("aria-pressed")).toBe("true");
});

it("does not loop workspace_list_entries when an absolute or failing ancestor path is opened", async () => {
  const host = new ScriptedHost();
  host.failAbsoluteDirectories = true;
  host.failDirectories.add("missing");
  host.files.set("/external/docs/plan.md", "# External Plan\n");
  host.files.set("missing/sub/file.ts", "export const x = 1;\n");

  const box = mountScripted(host, { initialPath: "/external/docs/plan.md" });
  const viewer = () => box.querySelector<HTMLElement>("[data-files-file]");
  await expect.poll(() => deepText(viewer()), { timeout: 10_000 }).toContain("External Plan");

  const settleFrames = async () => {
    for (let i = 0; i < 4; i++) await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
  };

  // Give effects and microtasks several frames to settle; an unstable `load` callback would spin endlessly here.
  await settleFrames();
  const absoluteListCalls = host.listFrames.filter((f) => (f.directoryPath ?? "").startsWith("/"));
  expect(absoluteListCalls.length).toBe(0);

  // A failing relative ancestor directory must also be requested at most once, never in a render loop.
  box.rerender({ initialPath: "missing/sub/file.ts", initialRevealId: 2 });
  await expect
    .poll(() => host.listFrames.filter((f) => f.directoryPath === "missing").length, { timeout: 5_000 })
    .toBe(1);
  await settleFrames();
  expect(host.listFrames.filter((f) => f.directoryPath === "missing").length).toBe(1);
});

it("makes a new folder from the tree header: Esc leaves, a taken name stays to fix, Enter makes it and selects it (New folder)", async () => {
  const { userEvent } = await import("vitest/browser");
  const host = new ScriptedHost();
  host.entries = [
    { path: "a.txt", kind: "file" },
    { path: "src", kind: "directory" },
  ];
  const box = mountScripted(host);
  await expect.poll(() => rowAttribute(box, "a.txt", "data-item-path"), { timeout: 10_000 }).toBe("a.txt");
  const button = () => box.querySelector<HTMLButtonElement>("[data-files-tree] [data-files-new-folder]");
  const field = () => box.querySelector<HTMLInputElement>("[data-new-folder-field] input");
  expect(button()?.getAttribute("aria-label")).toBe("New folder");

  button()!.click();
  await expect.poll(() => field() !== null && document.activeElement === field()).toBe(true);
  expect(box.querySelector("[data-new-folder-field] label")?.textContent).toBe("New folder in w");
  await userEvent.keyboard("{Escape}");
  await expect.poll(() => field()).toBeNull();
  expect(host.createFrames).toHaveLength(0);

  button()!.click();
  await expect.poll(() => field() !== null && document.activeElement === field()).toBe(true);
  await userEvent.keyboard("src{Enter}");
  await expect
    .poll(() => box.querySelector('[data-new-folder-field] [role="alert"]')?.textContent)
    .toBe("A file or folder with this name already exists.");
  expect(field()).not.toBeNull();
  await userEvent.fill(field()!, "drafts");
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => field()).toBeNull();
  expect(host.createFrames.map((frame) => frame.relativePath)).toEqual(["src", "drafts"]);
  expect(host.createFrames.at(-1)).toMatchObject({ cwd: "/w", threadId: "p3f-test" });
  await expect.poll(() => rowAttribute(box, "drafts/", "data-item-path"), { timeout: 10_000 }).toBe("drafts/");
  await expect.poll(() => rowAttribute(box, "drafts/", "aria-selected"), { timeout: 10_000 }).toBe("true");
  // Keyboard focus lands on the made folder's row, so arrows and Enter go on from there.
  await expect.poll(() => deepActiveElement()?.getAttribute("data-item-path") ?? deepActiveElement()?.tagName).toBe("drafts/");
});
