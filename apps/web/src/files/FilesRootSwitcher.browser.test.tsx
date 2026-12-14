// Browser tests for switching the base/root folder in V1FilesSurface (local, workspace subfolder,
// per-thread isolation, traversal/error rejection, 1-click reset, and remote Pen 2 scoping).
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { ThreadId } from "@goat2/contracts";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { threadKey } from "../host/threadIdentity.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, CommandError, HostFrame, ThreadCard } from "../host/wire.ts";
import { V1Boundary } from "../V1Boundary";
import { setFilesBrowseRoot } from "./filesBrowseRoot";
import { V1FilesSurface } from "./V1FilesSurface";
import "../components/files/FilePreviewPanel";

const cleanups: Array<() => void> = [];
afterEach(() => {
  while (cleanups.length) cleanups.pop()?.();
});

const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("root-switch-test"));

function walkShadow<T>(root: ParentNode | null, visit: (node: Element) => T | undefined): T | undefined {
  if (!root) return undefined;
  for (const el of root.querySelectorAll("*")) {
    const hit = visit(el);
    if (hit !== undefined) return hit;
    if (el.shadowRoot) {
      const inner = walkShadow(el.shadowRoot, visit);
      if (inner !== undefined) return inner;
    }
  }
  return undefined;
}

function rowAttribute(box: HTMLElement, path: string, attribute: string): string | null {
  return (
    walkShadow(box.querySelector("[data-files-tree]"), (el) =>
      el.getAttribute("data-item-path") === path ? (el.getAttribute(attribute) ?? "") : undefined,
    ) ?? null
  );
}

function clickRow(box: HTMLElement, path: string): boolean {
  const row = walkShadow(box.querySelector("[data-files-tree]"), (el) =>
    el.getAttribute("data-item-path") === path && el instanceof HTMLElement ? el : undefined,
  );
  if (!row) return false;
  row.click();
  return true;
}

function deepText(root: ParentNode | null): string {
  if (!root) return "";
  let out = "";
  for (const node of root.childNodes) {
    if (node.nodeType === Node.TEXT_NODE) out += node.textContent ?? "";
    else if (node instanceof Element) {
      if (node.shadowRoot) out += deepText(node.shadowRoot);
      out += deepText(node);
    }
  }
  return out;
}

class SwitcherScriptedHost implements Transport {
  readonly state = "open" as const;
  private cbs = new Set<(frame: HostFrame) => void>();
  threadScope = false;
  entries: Array<{ path: string; kind: "file" | "directory" }> = [];
  entriesByDir = new Map<string, Array<{ path: string; kind: "file" | "directory" }>>();
  dirErrors = new Map<string, { code: string; reason: string; message: string }>();
  files = new Map<string, string>();
  reads: string[] = [];
  listFrames: Array<Extract<ClientFrame, { type: "workspace_list_entries" }>> = [];
  createFrames: Array<Extract<ClientFrame, { type: "workspace_create_directory" }>> = [];
  browseFrames: Array<Extract<ClientFrame, { type: "browse_directory" }>> = [];
  browseErrors = new Map<string, { code: string; reason: string; message: string }>();
  cards: ThreadCard[] = [];

  send(frame: ClientFrame) {
    queueMicrotask(() => this.answer(frame));
  }
  emit(frame: HostFrame) {
    for (const cb of this.cbs) cb(frame);
  }
  private answer(frame: ClientFrame) {
    if (frame.type === "subscribe_host_status") {
      this.emit({
        type: "host_status",
        subId: frame.subId,
        ...(this.threadScope ? { workspaceFilesThreadScope: true } : {}),
        ...(this.cards.some((card) => card.machine != null) ? { remotePanels: true } : {}),
      } as HostFrame);
    } else if (frame.type === "subscribe_cards") {
      for (const card of this.cards) {
        this.emit({ type: "card_changed", subId: frame.subId, card });
      }
    } else if (frame.type === "subscribe_projects") {
      this.emit({ type: "projects", subId: frame.subId, projects: [] } as unknown as HostFrame);
    } else if (frame.type === "browse_directory") {
      this.browseFrames.push(frame);
      const err = this.browseErrors.get(frame.partialPath);
      this.emit(
        err !== undefined
          ? { type: "command_result", reqId: frame.reqId, ok: false, error: { ...(err as Omit<CommandError, "retryable">), retryable: false } }
          : { type: "command_result", reqId: frame.reqId, ok: false, error: { code: "not_found", reason: "path_missing", message: "The folder does not exist.", retryable: false } },
      );
    } else if (frame.type === "workspace_list_entries") {
      this.listFrames.push(frame);
      const directoryPath = frame.directoryPath ?? "";
      const dirError = this.dirErrors.get(directoryPath);
      const entries = this.entriesByDir.get(directoryPath) ?? this.entries;
      this.emit(
        dirError !== undefined
          ? { type: "command_result", reqId: frame.reqId, ok: false, error: { ...(dirError as Omit<CommandError, "retryable">), retryable: false } }
          : { type: "command_result", reqId: frame.reqId, ok: true, value: { workspaceListing: { entries, truncated: false } } },
      );
    } else if (frame.type === "workspace_read_file") {
      this.reads.push(frame.relativePath);
      const contents = this.files.get(frame.relativePath);
      this.emit(
        contents === undefined
          ? { type: "command_result", reqId: frame.reqId, ok: false, error: { code: "not_found", reason: "deleted_on_disk", message: "Missing.", retryable: false } }
          : {
              type: "command_result",
              reqId: frame.reqId,
              ok: true,
              value: {
                workspaceFile: {
                  relativePath: frame.relativePath,
                  contents,
                  byteLength: contents.length,
                  truncated: false,
                  version: "v1",
                },
              },
            },
      );
    } else if (frame.type === "workspace_create_directory") {
      this.createFrames.push(frame);
      const parent = frame.relativePath.includes("/")
        ? frame.relativePath.slice(0, frame.relativePath.lastIndexOf("/"))
        : "";
      const current = this.entriesByDir.get(parent) ?? this.entries;
      this.entriesByDir.set(parent, [...current, { path: frame.relativePath, kind: "directory" }]);
      this.emit({
        type: "command_result",
        reqId: frame.reqId,
        ok: true,
        value: { workspaceDirectoryCreated: { relativePath: frame.relativePath } },
      });
    } else if (frame.type === "workspace_git_status") {
      this.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { workspaceGitStatus: { entries: [], truncated: false } } } as HostFrame);
    } else if (frame.type === "subscribe_workspace") {
      this.emit({ type: "workspace_watching", subId: frame.subId, directories: frame.directories });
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

function mountSurface(
  host: SwitcherScriptedHost,
  options: { cwd?: string; surfaceId?: string; ref?: typeof threadRef; desktop?: boolean } = {},
) {
  const box = document.createElement("div");
  box.style.cssText = "display:flex;width:900px;height:500px";
  document.body.append(box);
  const root = createRoot(box);
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "test" });
  root.render(
    <HostProvider value={{ client, now: () => new Date(), desktop: options.desktop ?? false, build: null }}>
      <V1Boundary style={{ display: "flex", flex: "1 1 0%", height: "100%", minWidth: 0 }}>
        <V1FilesSurface
          cwd={options.cwd ?? "/w"}
          surfaceId={options.surfaceId ?? "switcher-test"}
          threadRef={options.ref ?? threadRef}
        />
      </V1Boundary>
    </HostProvider>,
  );
  cleanups.push(() => {
    root.unmount();
    box.remove();
  });
  return box;
}

it("switches base folder to another folder, reads files under it, rejects traversal/missing/file paths, and resets in 1 click", async () => {
  setFilesBrowseRoot(`${threadRef.threadId}::switcher-test::/w`, null);
  localStorage.clear();
  const { userEvent } = await import("vitest/browser");
  const host = new SwitcherScriptedHost();
  host.threadScope = true;
  host.entries = [
    { path: "README.md", kind: "file" },
    { path: "packages", kind: "directory" },
  ];
  host.entriesByDir.set("/other-project", [
    { path: "/other-project/guide.md", kind: "file" },
    { path: "/other-project/src", kind: "directory" },
  ]);
  host.dirErrors.set("/missing-dir", {
    code: "not_found",
    reason: "directory_list_failed",
    message: "The directory does not exist.",
  });
  host.dirErrors.set("/other-project/guide.md", {
    code: "failed_precondition",
    reason: "not_a_directory",
    message: "The path is not a directory.",
  });
  host.files.set("/other-project/guide.md", "# Other Project Guide\n");

  const box = mountSurface(host);
  await expect.poll(() => rowAttribute(box, "README.md", "data-item-path"), { timeout: 10_000 }).toBe("README.md");
  expect(box.querySelector("[data-files-custom-root]")?.getAttribute("data-files-custom-root")).toBe("false");
  expect(box.querySelector("[data-files-reset-root]")).toBeNull();

  // Open switcher popover.
  box.querySelector<HTMLButtonElement>("[data-files-root-switcher]")!.click();
  const input = () => document.querySelector<HTMLInputElement>("[data-files-root-input]");
  const apply = () => document.querySelector<HTMLButtonElement>("[data-files-root-apply]");
  const errorBox = () => document.querySelector<HTMLElement>("[data-files-root-error]");
  await expect.poll(() => input() !== null, { timeout: 5_000 }).toBe(true);

  // Traversal path (`..`) is rejected immediately without switching root.
  await userEvent.fill(input()!, "/other-project/../secret");
  apply()!.click();
  await expect.poll(() => errorBox()?.textContent ?? "").toContain("..");
  expect(box.querySelector("[data-files-active-root]")?.getAttribute("data-files-active-root")).toBe("/w");

  // Missing folder error is surfaced cleanly without switching root.
  await userEvent.fill(input()!, "/missing-dir");
  apply()!.click();
  await expect.poll(() => errorBox()?.textContent ?? "").toContain("does not exist");
  expect(box.querySelector("[data-files-active-root]")?.getAttribute("data-files-active-root")).toBe("/w");

  // File path (not a directory) is rejected cleanly.
  await userEvent.fill(input()!, "/other-project/guide.md");
  apply()!.click();
  await expect.poll(() => errorBox()?.textContent ?? "").toContain("not a folder");
  expect(box.querySelector("[data-files-active-root]")?.getAttribute("data-files-active-root")).toBe("/w");

  // Valid folder switches root, keeping cwd = default workspace and directoryPath = /other-project.
  await userEvent.fill(input()!, "/other-project");
  apply()!.click();
  await expect
    .poll(() => box.querySelector("[data-files-active-root]")?.getAttribute("data-files-active-root"), { timeout: 10_000 })
    .toBe("/other-project");
  expect(box.querySelector("[data-files-custom-root]")?.getAttribute("data-files-custom-root")).toBe("true");
  expect(box.querySelector("[data-files-reset-root]")).not.toBeNull();
  expect(box.querySelector("[data-files-tree] [data-files-new-folder]")).toBeNull();

  await expect.poll(() => rowAttribute(box, "guide.md", "data-item-path"), { timeout: 10_000 }).toBe("guide.md");
  const switchedList = host.listFrames.find((f) => f.directoryPath === "/other-project");
  expect(switchedList).toMatchObject({ cwd: "/w", directoryPath: "/other-project", threadId: "root-switch-test" });

  // Clicking a file opens it read-only under the new root and highlights it in the tree.
  await expect.poll(() => clickRow(box, "guide.md"), { timeout: 10_000 }).toBe(true);
  await expect.poll(() => host.reads, { timeout: 10_000 }).toContain("/other-project/guide.md");
  await expect.poll(() => box.querySelector("[data-file-breadcrumbs]")?.textContent).toBe("guide.md");
  const viewer = () => box.querySelector<HTMLElement>("[data-files-file]");
  await expect.poll(() => deepText(viewer()), { timeout: 10_000 }).toContain("Other Project Guide");
  await expect.poll(() => rowAttribute(box, "guide.md", "aria-selected"), { timeout: 5_000 }).toBe("true");

  // The root crumb opens the active folder without resetting the switcher or dropping the return trail.
  const openRoot = box.querySelector<HTMLButtonElement>("[data-files-open-root]");
  expect(openRoot).not.toBeNull();
  await userEvent.click(openRoot!);
  await expect.poll(() => box.querySelector("[data-current-file-crumb=true]")?.getAttribute("data-file-path")).toBe("/other-project");
  expect(box.querySelector("[data-files-active-root]")?.getAttribute("data-files-active-root")).toBe("/other-project");
  const backToFile = box.querySelector<HTMLButtonElement>('[data-file-path="/other-project/guide.md"] button');
  expect(backToFile?.textContent).toBe("guide.md");
  await userEvent.click(backToFile!);
  await expect.poll(() => deepText(viewer())).toContain("Other Project Guide");

  // 1-click Reset returns immediately to default workspace root and restores New folder.
  box.querySelector<HTMLButtonElement>("[data-files-reset-root]")!.click();
  await expect
    .poll(() => box.querySelector("[data-files-active-root]")?.getAttribute("data-files-active-root"), { timeout: 10_000 })
    .toBe("/w");
  expect(box.querySelector("[data-files-custom-root]")?.getAttribute("data-files-custom-root")).toBe("false");
  expect(box.querySelector("[data-files-reset-root]")).toBeNull();
  await expect.poll(() => rowAttribute(box, "README.md", "data-item-path"), { timeout: 10_000 }).toBe("README.md");
  expect(box.querySelector("[data-files-tree] [data-files-new-folder]")).not.toBeNull();
});

it("keeps subfolder roots inside workspace writable, scopes and selects new folders inside subfolder, and isolates overrides per thread", async () => {
  setFilesBrowseRoot(`${threadRef.threadId}::switcher-test::/w`, null);
  const otherRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("other-thread"));
  setFilesBrowseRoot(`${otherRef.threadId}::other-thread-surface::/w`, null);
  localStorage.clear();
  const { userEvent } = await import("vitest/browser");
  const host = new SwitcherScriptedHost();
  host.entries = [{ path: "README.md", kind: "file" }];
  host.entriesByDir.set("packages/web", [
    { path: "packages/web/index.ts", kind: "file" },
  ]);
  host.files.set("packages/web/index.ts", "export const ok = true;\n");

  const box = mountSurface(host);
  await expect.poll(() => rowAttribute(box, "README.md", "data-item-path"), { timeout: 10_000 }).toBe("README.md");

  // Switch to an in-workspace subfolder `/w/packages/web`.
  box.querySelector<HTMLButtonElement>("[data-files-root-switcher]")!.click();
  const input = () => document.querySelector<HTMLInputElement>("[data-files-root-input]");
  await expect.poll(() => input() !== null, { timeout: 5_000 }).toBe(true);
  await userEvent.fill(input()!, "/w/packages/web");
  document.querySelector<HTMLButtonElement>("[data-files-root-apply]")!.click();

  await expect
    .poll(() => box.querySelector("[data-files-active-root]")?.getAttribute("data-files-active-root"), { timeout: 10_000 })
    .toBe("/w/packages/web");
  await expect.poll(() => rowAttribute(box, "index.ts", "data-item-path"), { timeout: 10_000 }).toBe("index.ts");

  // Opening a file inside the workspace subfolder keeps it workspace-relative (`packages/web/index.ts`).
  await expect.poll(() => clickRow(box, "index.ts"), { timeout: 10_000 }).toBe(true);
  await expect.poll(() => host.reads, { timeout: 10_000 }).toContain("packages/web/index.ts");
  await expect.poll(() => box.querySelector("[data-file-breadcrumbs]")?.textContent).toBe("index.ts");

  // Creating a new folder inside the subfolder targets `packages/web/components` AND selects `components/` in the tree.
  box.querySelector<HTMLButtonElement>("[data-files-tree] [data-files-new-folder]")!.click();
  const field = () => box.querySelector<HTMLInputElement>("[data-new-folder-field] input");
  await expect.poll(() => field() !== null).toBe(true);
  await userEvent.fill(field()!, "components");
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => host.createFrames.length, { timeout: 5_000 }).toBe(1);
  expect(host.createFrames[0]).toMatchObject({ cwd: "/w", relativePath: "packages/web/components" });
  await expect.poll(() => rowAttribute(box, "components/", "aria-selected"), { timeout: 5_000 }).toBe("true");

  // Another thread mounted concurrently is completely unaffected by the first thread's override.
  const secondBox = mountSurface(host, { surfaceId: "other-thread-surface", ref: otherRef });
  await expect
    .poll(() => secondBox.querySelector("[data-files-active-root]")?.getAttribute("data-files-active-root"))
    .toBe("/w");
  expect(secondBox.querySelector("[data-files-custom-root]")?.getAttribute("data-files-custom-root")).toBe("false");
});

it("scopes folder switcher to remote Pen 2 machine, hides local native picker, and handles remote_outdated gracefully", async () => {
  localStorage.clear();
  const { userEvent } = await import("vitest/browser");
  const prevDesktop = window.goat2Desktop;
  Object.defineProperty(window, "goat2Desktop", {
    configurable: true,
    writable: true,
    value: {
      ...(prevDesktop ?? {}),
      pickFolder: async () => "/local/should-never-open",
    },
  });
  cleanups.push(() => {
    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      writable: true,
      value: prevDesktop,
    });
  });

  const host = new SwitcherScriptedHost();
  const remoteMachine = { nodeId: "peer-macmini", name: "Mac mini" };
  const remoteCard = {
    id: "thr-remote",
    title: "Remote work",
    status: "idle",
    kind: "user",
    machine: remoteMachine,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-6.1-terra" },
      runtimeMode: "full-access",
      cwd: "/remote/repo",
    },
    workspace: { root: "/remote/repo", mode: "local" },
  } as unknown as ThreadCard;
  host.cards = [remoteCard];
  host.entries = [{ path: "remote.txt", kind: "file" }];
  host.browseErrors.set("/remote/", {
    code: "failed_precondition",
    reason: "remote_outdated",
    message: "Mac mini runs an older GOAT 2",
  });

  const remoteKey = threadKey(remoteCard.id, remoteMachine);
  const remoteRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(remoteKey));
  setFilesBrowseRoot(`${remoteRef.threadId}::remote-files::/remote/repo`, null);

  const box = mountSurface(host, {
    cwd: "/remote/repo",
    surfaceId: "remote-files",
    ref: remoteRef,
    desktop: true,
  });

  await expect.poll(() => rowAttribute(box, "remote.txt", "data-item-path"), { timeout: 10_000 }).toBe("remote.txt");
  box.querySelector<HTMLButtonElement>("[data-files-root-switcher]")!.click();
  await expect.poll(() => document.querySelector("[data-files-root-popover]") !== null, { timeout: 5_000 }).toBe(true);

  // Remote machine badge is displayed; local Desktop native picker is strictly hidden!
  expect(document.querySelector("[data-files-root-machine]")?.getAttribute("data-files-root-machine")).toBe("peer-macmini");
  expect(document.querySelector("[data-files-root-pick-native]")).toBeNull();

  // Typing a path routes browse_directory with machine=remoteMachine and surfaces remote_outdated cleanly.
  const input = document.querySelector<HTMLInputElement>("[data-files-root-input]")!;
  await userEvent.fill(input, "/remote/");
  await expect
    .poll(() => host.browseFrames.some((f) => f.partialPath === "/remote/" && f.machine?.nodeId === "peer-macmini"), {
      timeout: 5_000,
    })
    .toBe(true);
  await expect
    .poll(() => document.querySelector("[data-files-root-notice]")?.textContent ?? "", { timeout: 5_000 })
    .toContain("Update GOAT 2");
});
