import { describe, expect, it } from "vite-plus/test";
import { sideChatMarker } from "./sideChatMarker";

const sideChat = {
  environmentId: "env-a",
  sideChatOf: "parent",
  lineage: { relationshipToParent: null },
};
const parent = {
  environmentId: "env-a",
  id: "parent",
  title: "Fix the login flow",
  archivedAt: null,
  deletedAt: null,
};

describe("sideChatMarker", () => {
  it("marks nothing on a thread that is not a side chat", () => {
    expect(sideChatMarker({ ...sideChat, sideChatOf: null }, parent)).toBeNull();
    expect(
      sideChatMarker({ environmentId: "env-a", lineage: sideChat.lineage }, parent),
    ).toBeNull();
  });

  // Subagents copy their parent thread, side chat link included.
  it("marks nothing on a subagent of a side chat", () => {
    expect(
      sideChatMarker({ ...sideChat, lineage: { relationshipToParent: "subagent" } }, parent),
    ).toBeNull();
  });

  it("links a live parent by its title and reference", () => {
    expect(sideChatMarker(sideChat, parent)).toEqual({
      parent: { environmentId: "env-a", threadId: "parent", title: "Fix the login flow" },
    });
  });

  // Archived and deleted shells leave the device's index; these guard a stale shell.
  it("does not link an archived parent", () => {
    expect(sideChatMarker(sideChat, { ...parent, archivedAt: "2026-11-11T00:00:00.000Z" })).toEqual(
      { parent: null },
    );
  });

  it("does not link a deleted parent", () => {
    expect(sideChatMarker(sideChat, { ...parent, deletedAt: "2026-11-11T00:00:00.000Z" })).toEqual({
      parent: null,
    });
  });

  it("does not link a parent that is unknown or not loaded yet", () => {
    expect(sideChatMarker(sideChat, null)).toEqual({ parent: null });
  });

  it("does not link a thread with the parent's id in another environment", () => {
    expect(sideChatMarker(sideChat, { ...parent, environmentId: "env-b" })).toEqual({
      parent: null,
    });
  });

  it("links a remote side chat only to its machine-scoped parent on the same machine", () => {
    const remoteParentId = "goat2-remote:studio:parent";
    const remoteSideId = "goat2-remote:studio:side";
    const remoteParent = { ...parent, id: remoteParentId };
    expect(
      sideChatMarker({ ...sideChat, id: remoteSideId, sideChatOf: remoteParentId }, remoteParent),
    ).toEqual({
      parent: { environmentId: "env-a", threadId: remoteParentId, title: "Fix the login flow" },
    });
    // Stale unscoped sideChatOf on a remote thread must never bind to a local thread with the same raw id.
    expect(sideChatMarker({ ...sideChat, id: remoteSideId, sideChatOf: "parent" }, parent)).toEqual(
      { parent: null },
    );
    // Different remote machine must never match.
    expect(
      sideChatMarker(
        { ...sideChat, id: remoteSideId, sideChatOf: "goat2-remote:other:parent" },
        { ...parent, id: "goat2-remote:other:parent" },
      ),
    ).toEqual({ parent: null });
  });
});
