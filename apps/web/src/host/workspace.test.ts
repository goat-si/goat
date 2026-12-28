// Lane P3-F: the client's workspace commands and folder watches against the demo host.
import { expect, it } from "vitest";
import { HostClient } from "./client.ts";
import type { WorkspaceWatchFrame } from "@goat2/client";
import { demoWorld } from "./demoWorld.ts";
import { FakeHost } from "./fakeHost.ts";
import { memoryStorage } from "./outbox.ts";

const settle = () => new Promise((resolve) => setTimeout(resolve, 5));

it("lists one folder with ignore labels and watches the open folders", async () => {
  const host = new FakeHost(demoWorld(), {});
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "test" });
  await settle();
  const listed = await client.workspaceListEntries("/demo", "");
  expect(listed.ok).toBe(true);
  const entries = listed.ok ? listed.value?.workspaceListing?.entries ?? [] : [];
  expect(entries.find((e) => e.path === "node_modules")).toEqual({ path: "node_modules", kind: "directory", ignored: true });
  expect(entries.find((e) => e.path === "src")).toEqual({ path: "src", kind: "directory" });
  const missing = await client.workspaceListEntries("/demo", "nope");
  expect(missing.ok).toBe(false);

  const frames: WorkspaceWatchFrame[] = [];
  const watch = client.watchWorkspace("/demo", ["", "src", "gone"], (frame) => frames.push(frame));
  await settle();
  expect(frames.at(-1)).toMatchObject({ type: "workspace_watching", directories: ["", "src"], failed: ["gone"] });
  watch.update(["", "src", "src/lib"]);
  await settle();
  expect(frames.at(-1)).toMatchObject({ type: "workspace_watching", directories: ["", "src", "src/lib"] });
  const sent = frames.length;
  watch.close();
  await settle();
  expect(frames.length).toBe(sent);
});
