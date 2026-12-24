// Lane RP review P1: adding a folder that already is a project on the New chat's other machine opens that project's
// latest open thread there. Cards are held by key, and a remote card's key names its machine (threadKey), so the key
// is what opens it, never the bare thread id (which may also be a thread of this machine).
import { afterEach, expect, it, vi } from "vitest";
import { ProjectId } from "@goat2/contracts";
import { scopeProjectRef } from "@goat2/client/scoped-refs";
import type { Project, ThreadCard } from "@goat2/contracts-rs";
import { threadKey } from "../host/threadIdentity.ts";
import { applyNewThreadDefault, __resetNewThreadDraftForTests, readNewThreadDraft, targetNewThreadMachine } from "../newThreadDraft";
import { clearPalettePortStateForTests, installPalettePort, recordCreatedProjectAlias, type PaletteHostPort } from "../palette/palettePort";
import { useNewThreadHandler } from "../palette/useHandleNewThread";

afterEach(() => { clearPalettePortStateForTests(); __resetNewThreadDraftForTests(); });

const project: Project = { id: "api", title: "api", workspaceRoot: "/home/ubuntu/api", defaultModelSelection: null, scripts: [], createdAt: "2026-12-01T00:00:00Z", updatedAt: "2026-12-01T00:00:00Z", deletedAt: null };
const card = (updatedAt: string, machine?: { nodeId: string; name: string }) => ({
  id: "t-1", kind: "user", projectId: "api", archivedAt: null, parent: null, updatedAt, ...(machine ? { machine } : {}),
}) as unknown as ThreadCard;

function port(cards: Record<string, ThreadCard>) {
  const openThread = vi.fn();
  const openNewThread = vi.fn();
  installPalettePort({ cards: () => cards, openThread, openNewThread } as unknown as PaletteHostPort);
  return { openThread, openNewThread };
}

it("opens the other machine's latest open thread of an existing project by its card key", async () => {
  const cc07 = { nodeId: "cc-07", name: "cc-07" };
  targetNewThreadMachine(cc07);
  // The same thread id is also a (newer) thread of this machine in a project with the same id.
  const remoteKey = threadKey("t-1", cc07);
  const { openThread, openNewThread } = port({ [remoteKey]: card("2026-12-02T00:00:00Z", cc07), "t-1": card("2026-12-05T00:00:00Z") });
  recordCreatedProjectAlias("client-id", { project, created: false });
  await useNewThreadHandler()(scopeProjectRef("cc-07" as never, ProjectId.make("client-id")));
  expect(openThread).toHaveBeenCalledWith(remoteKey);
  expect(openNewThread).not.toHaveBeenCalled();
});

it("a project new on the other machine opens New chat there, in that project", async () => {
  const cc07 = { nodeId: "cc-07", name: "cc-07" };
  targetNewThreadMachine(cc07);
  const { openThread, openNewThread } = port({ "t-1": card("2026-12-05T00:00:00Z") });
  recordCreatedProjectAlias("client-id", { project, created: true });
  await useNewThreadHandler()(scopeProjectRef("cc-07" as never, ProjectId.make("client-id")));
  expect(openThread).not.toHaveBeenCalled();
  expect(openNewThread).toHaveBeenCalledTimes(1);
  expect(readNewThreadDraft().machine?.nodeId).toBe("cc-07");
  expect(readNewThreadDraft().projectId).toBe("api");
});

it("retains a remote project alias against a conflicting default", async () => {
  const machine = { nodeId: "cc-07", name: "Seven" };
  const { openNewThread } = port({});
  recordCreatedProjectAlias("client-id", { project, created: true, machine });
  await useNewThreadHandler()(scopeProjectRef("cc-07" as never, ProjectId.make("client-id")));
  expect(openNewThread).toHaveBeenCalledWith({ intent: "explicit", machine });
  applyNewThreadDefault(readNewThreadDraft().generation, { kind: "local", source: "hub" });
  expect(readNewThreadDraft()).toMatchObject({ machine, projectId: "api" });
});
