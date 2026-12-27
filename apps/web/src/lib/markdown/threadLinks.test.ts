import { describe, expect, it } from "vitest";
import { EnvironmentId, ThreadId } from "@goat2/contracts";

import { formatThreadLink, parseThreadLinkHref, resolveThreadLinkRef } from "./threadLinks.ts";

const ref = (environmentId: string, threadId = "chat-1") => ({
  environmentId: EnvironmentId.make(environmentId),
  threadId: ThreadId.make(threadId),
});

describe("thread link destinations", () => {
  it("prefers the local literal id, then the local decoded id, over remote matches", () => {
    const source = ref("local", "provider%3A1");
    const decoded = ref("local", "provider:1");
    const remote = ref("remote", "provider%3A1");
    expect(resolveThreadLinkRef(source, [remote, decoded, source])).toEqual(source);
    expect(resolveThreadLinkRef(source, [remote, decoded])).toEqual(decoded);
  });

  it("opens the unique matching chat in another environment", () => {
    const destination = ref("remote");
    expect(resolveThreadLinkRef(ref("local"), [ref("local", "other-chat"), destination])).toEqual(
      destination,
    );
  });

  it("leaves ambiguous or missing destinations unresolved", () => {
    const source = ref("local", "provider%3A1");
    const literal = ref("remote", "provider%3A1");
    const decoded = ref("remote", "provider:1");
    expect(
      resolveThreadLinkRef(source, [literal, ref("other-remote", literal.threadId), decoded]),
    ).toBeNull();
    expect(
      resolveThreadLinkRef(source, [decoded, ref("other-remote", decoded.threadId)]),
    ).toBeNull();
    expect(resolveThreadLinkRef(source, [ref("remote", "other-chat")])).toBeNull();
  });
});

describe("thread links", () => {

  it("keeps a thread id with parentheses or a closing paren readable", () => {
    for (const threadId of ["mcp:launch:qa(1)", "mcp:launch:qa)"]) {
      const link = formatThreadLink(threadId, "Original");
      expect(link).toBe(`[Original](<goat-thread://v1/${threadId}>)`);
      expect(parseThreadLinkHref(link.slice(link.indexOf("(<") + 2, -2))).toBe(threadId);
    }
  });
  it("takes the thread id verbatim, percent escapes included", () => {
    expect(parseThreadLinkHref("t3-thread://v1/mcp:1234")).toBe("mcp:1234");
    expect(parseThreadLinkHref("t3-thread://v1/thread:delegated-task:mcp%3A1")).toBe(
      "thread:delegated-task:mcp%3A1",
    );
  });

  it("rejects other links and an empty id", () => {
    expect(parseThreadLinkHref("https://exa.test")).toBeNull();
    expect(parseThreadLinkHref("t3-thread://v1/")).toBeNull();
    expect(parseThreadLinkHref("t3-thread://v1/ ")).toBeNull();
  });

  it("writes the thread id verbatim so the link opens that exact thread", () => {
    const link = formatThreadLink("thread:delegated-task:mcp%3A1", "Fix");
    expect(link).toBe("[Fix](goat-thread://v1/thread:delegated-task:mcp%3A1)");
    expect(parseThreadLinkHref(link.slice(link.indexOf("](") + 2, -1))).toBe(
      "thread:delegated-task:mcp%3A1",
    );
  });

  it("formats a label that would otherwise break the Markdown link", () => {
    expect(formatThreadLink("t1", "Fix [ci] \\ build")).toBe("[Fix ci build](goat-thread://v1/t1)");
    expect(formatThreadLink("t1", " ] ")).toBe("[t1](goat-thread://v1/t1)");
  });
});
