// P3-F done criteria 7 and the tree layout (PRD part3/files.md "트리는 패널 오른쪽 끝", decision 8), in Chromium: the
// Files tab puts v1's tree at the right edge at 216px, folds it below 480px of panel width, and keeps a manual open or
// close per tab. Served by the demo host's workspace frames.
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { HostClient } from "../../../../host/client.ts";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { FakeHost } from "../../../../host/fakeHost.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../../../host/transport.ts";
import type { ClientFrame, HostFrame } from "../../../../host/wire.ts";
import { V1Boundary } from "../../V1Boundary";
import { FILES_TREE_WIDTH, V1FilesSurface } from "./V1FilesSurface";

const cleanups: Array<() => void> = [];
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
          <V1FilesSurface key={id} cwd="/demo/web-dashboard" surfaceId={id} />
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
const toggle = (box: HTMLElement) => box.querySelector<HTMLButtonElement>("[data-files-tree-toggle]");
/** The toggle's pressed state, once the surface has drawn and measured itself. */
const pressed = (box: HTMLElement) => toggle(box)?.getAttribute("aria-pressed") ?? null;

it("draws v1's tree at the right edge, 216px wide, and lists the workspace", async () => {
  const { box } = mount(900);
  await expect.poll(() => tree(box)).not.toBeNull();
  const rect = tree(box)!.getBoundingClientRect();
  expect(Math.round(rect.width)).toBe(FILES_TREE_WIDTH);
  expect(Math.round(rect.right)).toBe(Math.round(box.getBoundingClientRect().right));
  await expect.poll(() => box.querySelector("[data-file-browser-panel]")).not.toBeNull();
  // The tree finished its first listing (v1 hides "Loading files…" once the root is listed).
  await expect.poll(() => box.textContent?.includes("Loading files")).toBe(false);
});

it("folds the tree below 480px and keeps a manual choice per tab", async () => {
  const narrow = mount(460, "files-narrow");
  await expect.poll(() => pressed(narrow.box)).toBe("false");
  expect(tree(narrow.box)).toBeNull();
  toggle(narrow.box)!.click();
  await expect.poll(() => tree(narrow.box)).not.toBeNull();
  // Another tab of the same width still follows the width rule; the first keeps its choice.
  narrow.render("files-other");
  await expect.poll(() => pressed(narrow.box)).toBe("false");
  expect(tree(narrow.box)).toBeNull();
  narrow.render("files-narrow");
  await expect.poll(() => tree(narrow.box)).not.toBeNull();
  toggle(narrow.box)!.click();
  await expect.poll(() => tree(narrow.box)).toBeNull();
});

it("keeps each thread's Files tab apart: a fold choice in one thread does not reach another", async () => {
  const { useRightPanelStore } = await import("../../../rightPanelStore");
  const { rightPanelThreadRef, V1ThreadRightPanel } = await import("../rightPanel/V1ThreadRightPanel");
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
  await expect.poll(() => tree(box)).not.toBeNull();
  toggle(box)!.click();
  await expect.poll(() => tree(box)).toBeNull();
  show("p3f-b", "/demo/b");
  await expect.poll(() => box.querySelector("[data-file-browser-panel]")?.getAttribute("data-file-browser-panel")).toContain("/demo/b");
  expect(tree(box)).not.toBeNull();
  show("p3f-a", "/demo/a");
  await expect.poll(() => pressed(box)).toBe("false");
});

/** A host that answers only the Files frames, scripted per test. */
class ScriptedHost implements Transport {
  readonly state = "open" as const;
  private cbs = new Set<(frame: HostFrame) => void>();
  failRoot = false;
  refuseWatch = false;
  subId: string | null = null;
  send(frame: ClientFrame) {
    queueMicrotask(() => this.answer(frame));
  }
  emit(frame: HostFrame) {
    for (const cb of this.cbs) cb(frame);
  }
  private answer(frame: ClientFrame) {
    if (frame.type === "workspace_list_entries") {
      this.emit(
        this.failRoot && frame.directoryPath === ""
          ? { type: "command_result", reqId: frame.reqId, ok: false, error: { code: "not_found", reason: "workspace_root_not_found", message: "Workspace root does not exist", retryable: false } }
          : { type: "command_result", reqId: frame.reqId, ok: true, value: { workspaceListing: { entries: [{ path: "a.txt", kind: "file" }], truncated: false } } },
      );
    } else if (frame.type === "subscribe_workspace") {
      this.subId = frame.subId;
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

function mountScripted(host: ScriptedHost) {
  const box = document.createElement("div");
  box.style.cssText = "display:flex;width:900px;height:500px";
  document.body.append(box);
  const root = createRoot(box);
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "test" });
  root.render(
    <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
      <V1Boundary style={{ display: "flex", flex: "1 1 0%", height: "100%", minWidth: 0 }}>
        <V1FilesSurface cwd="/w" surfaceId="scripted" />
      </V1Boundary>
    </HostProvider>,
  );
  cleanups.push(() => {
    root.unmount();
    box.remove();
  });
  return box;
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
