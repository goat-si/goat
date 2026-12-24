// Red-first regression for the 2026-12-08 white screen (renderer OOM): useDirectoryEntries wrote `ref.current` during
// render and carried react-hooks suppressions, so React Compiler skipped the whole hook and every render returned a
// fresh `entries` array. FileBrowserPanel keys an effect on that array (FileBrowserPanel.tsx, the expanded-folder
// restore effect) and loads folders from it; a folder whose read fails sets state, renders, gets a new `entries`,
// runs the effect and reads the folder again, forever. Runs in the browser project, compiled as the app ships.
import { useEffect } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { HostClient } from "../../host/client.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../host/transport.ts";
import type { ClientFrame, HostFrame } from "../../host/wire.ts";
import { GOAT2_ENVIRONMENT_ID } from "../../environment";
import { useDirectoryEntries } from "./useDirectoryEntries";

/** Answers the Files frames: every folder lists one file, `missing` always fails. */
class FailingFolderHost implements Transport {
  readonly state = "open" as const;
  private cbs = new Set<(frame: HostFrame) => void>();
  listed: string[] = [];
  send(frame: ClientFrame) {
    queueMicrotask(() => this.answer(frame));
  }
  emit(frame: HostFrame) {
    for (const cb of this.cbs) cb(frame);
  }
  private answer(frame: ClientFrame) {
    if (frame.type === "workspace_list_entries") {
      const directoryPath = frame.directoryPath ?? "";
      this.listed.push(directoryPath);
      this.emit(
        directoryPath === "missing"
          ? { type: "command_result", reqId: frame.reqId, ok: false, error: { code: "not_found", reason: "outside_workspace", message: "Outside workspace", retryable: false } }
          : { type: "command_result", reqId: frame.reqId, ok: true, value: { workspaceListing: { entries: [{ path: "a.txt", kind: "file" }], truncated: false } } },
      );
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

let renders = 0;
const seen = { entries: new Set<unknown>(), load: new Set<unknown>() };

/** FileBrowserPanel's shape: an effect keyed on the hook's `entries` and `load` that opens a folder. */
function Panel() {
  const { entries, load, ready } = useDirectoryEntries(GOAT2_ENVIRONMENT_ID, "/w");
  renders++;
  seen.entries.add(entries);
  seen.load.add(load);
  useEffect(() => {
    if (ready) void load("missing");
  }, [entries, load, ready]);
  return null;
}

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
});

const frames = async (count: number) => {
  for (let i = 0; i < count; i++) await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
};

it("reads a failing folder once: entries and load keep their identity while only errors change", async () => {
  renders = 0;
  seen.entries.clear();
  seen.load.clear();
  const host = new FailingFolderHost();
  const box = document.createElement("div");
  document.body.append(box);
  const root = createRoot(box);
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "test" });
  root.render(
    <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
      <Panel />
    </HostProvider>,
  );
  cleanups.push(() => {
    root.unmount();
    box.remove();
    client.close();
  });

  await expect.poll(() => host.listed.includes("missing")).toBe(true);
  await frames(10);
  // Before the fix the failed read re-ran on every render: hundreds of reads within these frames.
  expect(host.listed.filter((path) => path === "missing")).toHaveLength(1);
  // The root listing and the failure each change state once; a bounded handful of renders, not a loop.
  expect(renders).toBeLessThan(20);
  expect(seen.load.size).toBe(1);
  // One array before the root is listed, one after; the failed read only changes `errors`.
  expect(seen.entries.size).toBeLessThanOrEqual(2);
});

it("says when git left new files out, and not once a later answer is whole", async () => {
  const host = new FailingFolderHost();
  let degradedReason: string | undefined = "wsl_cross_mount_slow";
  const answers: boolean[] = [];
  let refresh = () => {};
  const send = host.send.bind(host);
  host.send = (frame) => {
    if (frame.type !== "workspace_git_status") return send(frame);
    queueMicrotask(() => host.emit({
      type: "command_result", reqId: frame.reqId, ok: true,
      value: { workspaceGitStatus: { entries: [{ path: "a.txt", status: "modified" }], truncated: false, ...(degradedReason ? { degradedReason } : {}) } },
    } as HostFrame));
  };
  function Status() {
    const tree = useDirectoryEntries(GOAT2_ENVIRONMENT_ID, "/slow");
    useEffect(() => {
      refresh = tree.refresh;
      if (tree.gitStatus.length > 0) answers.push(tree.gitStatusPartial);
    });
    return null;
  }
  const box = document.createElement("div");
  document.body.append(box);
  const root = createRoot(box);
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "test" });
  root.render(
    <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
      <Status />
    </HostProvider>,
  );
  cleanups.push(() => {
    root.unmount();
    box.remove();
    client.close();
  });
  await expect.poll(() => answers.at(-1)).toBe(true);
  degradedReason = undefined;
  refresh();
  await expect.poll(() => answers.at(-1)).toBe(false);
});
