import { describe, expect, it } from "vite-plus/test";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import {
  findSideChat,
  parseSideChatCommand,
  remoteSideChatAllowed,
  scopedSideChatParentId,
} from "./sideChatCommand";

describe("mobile side chat commands", () => {
  it("recognizes both aliases only at the start of a whole message", () => {
    expect(parseSideChatCommand(" /SIDE  why? ")).toEqual({ prompt: "why?" });
    expect(parseSideChatCommand("/btw\nhello")).toEqual({ prompt: "hello" });
    expect(parseSideChatCommand("/side")).toEqual({ prompt: "" });
    expect(parseSideChatCommand("/sidebar")).toBeNull();
    expect(parseSideChatCommand("ask /side why")).toBeNull();
  });
  it("chooses the newest live side chat only in the parent environment", () => {
    const candidates = [
      {
        id: "a",
        environmentId: "one",
        sideChatOf: "parent",
        archivedAt: null,
        deletedAt: null,
        createdAt: "2026-01-01",
      },
      {
        id: "b",
        environmentId: "other",
        sideChatOf: "parent",
        archivedAt: null,
        deletedAt: null,
        createdAt: "2026-01-03",
      },
      {
        id: "c",
        environmentId: "one",
        sideChatOf: "parent",
        archivedAt: null,
        deletedAt: null,
        createdAt: "2026-01-02",
      },
      {
        id: "d",
        environmentId: "one",
        sideChatOf: "parent",
        archivedAt: "yes",
        deletedAt: null,
        createdAt: "2026-01-04",
      },
    ];
    expect(findSideChat(candidates, "one", "parent")?.id).toBe("c");
  });

  it("matches remote side chats only on the exact same machine node", () => {
    const remoteParent = "goat2-remote:studio:parent";
    const candidates = [
      {
        id: "local-impostor",
        environmentId: "one",
        sideChatOf: remoteParent,
        archivedAt: null,
        deletedAt: null,
        createdAt: "2026-01-05",
      },
      {
        id: "goat2-remote:other:side",
        environmentId: "one",
        sideChatOf: remoteParent,
        archivedAt: null,
        deletedAt: null,
        createdAt: "2026-01-04",
      },
      {
        id: "goat2-remote:studio:side",
        environmentId: "one",
        sideChatOf: remoteParent,
        archivedAt: null,
        deletedAt: null,
        createdAt: "2026-01-02",
      },
    ];
    expect(findSideChat(candidates, "one", remoteParent)?.id).toBe("goat2-remote:studio:side");
    expect(
      findSideChat(
        [
          {
            id: "goat2-remote:studio:stale-side",
            environmentId: "one",
            sideChatOf: "parent",
            archivedAt: null,
            deletedAt: null,
            createdAt: "2026-01-06",
          },
        ],
        "one",
        "parent",
      ),
    ).toBeNull();
  });

  it("gates remote side chats on remoteSideChatFork capability and valid machine-scoped thread ids", () => {
    expect(
      remoteSideChatAllowed({ remote: false, threadId: "local-1", remoteSideChatSupported: false }),
    ).toBe(true);
    expect(
      remoteSideChatAllowed({
        remote: true,
        threadId: "goat2-remote:studio:parent",
        remoteSideChatSupported: false,
      }),
    ).toBe(false);
    expect(
      remoteSideChatAllowed({
        remote: true,
        threadId: "unscoped-remote",
        remoteSideChatSupported: true,
      }),
    ).toBe(false);
    expect(
      remoteSideChatAllowed({
        remote: true,
        threadId: "goat2-remote:studio:parent",
        remoteSideChatSupported: true,
      }),
    ).toBe(true);
  });

  it("resolves sideChatOf parent lookup only when machine scope matches", () => {
    const env = EnvironmentId.make("env");
    expect(
      scopedSideChatParentId({
        environmentId: env,
        id: "side-1",
        sideChatOf: ThreadId.make("parent-1"),
      }),
    ).toBe("parent-1");
    expect(
      scopedSideChatParentId({
        environmentId: env,
        id: "side-1",
        sideChatOf: ThreadId.make("goat2-remote:studio:parent-1"),
      }),
    ).toBeNull();
    expect(
      scopedSideChatParentId({
        environmentId: env,
        id: "goat2-remote:studio:side-1",
        sideChatOf: ThreadId.make("goat2-remote:studio:parent-1"),
        source: { remoteMachine: { nodeId: "studio" } },
      }),
    ).toBe("goat2-remote:studio:parent-1");
    expect(
      scopedSideChatParentId({
        environmentId: env,
        id: "goat2-remote:studio:side-1",
        sideChatOf: ThreadId.make("parent-1"),
        source: { remoteMachine: { nodeId: "studio" } },
      }),
    ).toBeNull();
    expect(
      scopedSideChatParentId({
        environmentId: env,
        id: "goat2-remote:studio:side-1",
        sideChatOf: ThreadId.make("goat2-remote:other:parent-1"),
        source: { remoteMachine: { nodeId: "studio" } },
      }),
    ).toBeNull();
  });
});
