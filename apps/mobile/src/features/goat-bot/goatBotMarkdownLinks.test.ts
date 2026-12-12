import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { describe, expect, it } from "vite-plus/test";

import { goatBotMarkdownLinkTarget } from "./goatBotMarkdownLinks";
import { encodeRemoteMachineThreadId } from "@goat2/client";

const home = EnvironmentId.make("bot-home");
const chat = ThreadId.make("bot-chat");

describe("goatBotMarkdownLinkTarget", () => {
  it("opens web pages and threads of the shown history", () => {
    expect(goatBotMarkdownLinkTarget("https://a.dev/x", home, [])).toEqual({
      kind: "external",
      href: "https://a.dev/x",
    });
    expect(goatBotMarkdownLinkTarget("goat-thread://v1/worker", home, [])).toEqual({
      kind: "thread",
      thread: { environmentId: home, threadId: ThreadId.make("worker") },
    });
  });

  it.each([
    "intent://example/#Intent;scheme=test;end",
    "javascript:alert(1)",
    "JavaScript:alert(document.cookie)",
    "data:text/html,<script>alert(1)</script>",
    "vbscript:msgbox(1)",
    "mailto:someone@example.com",
    "custom-app://open",
  ])("opens nothing for %j", (href) => {
    expect(goatBotMarkdownLinkTarget(href, home, [], chat)).toBeNull();
  });

  it.each([
    ["file:///repo/src/app.ts#L10-L20", "/repo/src/app.ts", 10],
    ["/repo/docs/plan.md", "/repo/docs/plan.md", undefined],
    ["src/app.ts#L3", "src/app.ts", 3],
    ["docs/guide.md:42", "docs/guide.md", 42],
  ] as const)("opens %j in the conversation's file viewer", (href, path, line) => {
    expect(goatBotMarkdownLinkTarget(href, home, [], chat)).toEqual({
      kind: "file",
      environmentId: home,
      threadId: chat,
      path,
      ...(line === undefined ? {} : { line }),
    });
  });

  it("opens no file without the conversation it belongs to", () => {
    expect(goatBotMarkdownLinkTarget("/repo/src/app.ts", home, [])).toBeNull();
    expect(goatBotMarkdownLinkTarget("/repo/src/app.ts", null, [], chat)).toBeNull();
  });

  it("opens no thread when the shown history has no environment", () => {
    expect(goatBotMarkdownLinkTarget("goat-thread://v1/worker", null, [])).toBeNull();
  });

  it("opens a thread relayed from another machine on that machine", () => {
    const relayed = {
      environmentId: home,
      threadId: ThreadId.make(encodeRemoteMachineThreadId("node-cc-03", "worker")),
    };
    expect(goatBotMarkdownLinkTarget("goat-thread://v1/worker", home, [relayed])).toEqual({
      kind: "thread",
      thread: relayed,
    });
  });
});
