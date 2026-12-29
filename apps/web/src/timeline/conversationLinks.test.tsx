// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { EnvironmentId } from "@goat2/contracts";
import type { LogLine, ThreadCard, TurnItem } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { emptyState } from "../host/store.ts";
import ChatMarkdown from "../components/ChatMarkdown.tsx";
import { toastManager } from "../components/ui/toast.tsx";
import { setGoat2Navigator } from "../npm-shims/tanstack-react-router.tsx";
import { formatConversationLink, parseConversationLinkHref, parseThreadLinkHref } from "../lib/threadLinks.ts";
import { V1BotMarkdown } from "../BotMarkdown.tsx";
import {
  extractConversationSubagents,
  matchConversationSubagent,
  resolveConversationLink,
  type ConversationSubagentCandidate,
} from "./conversationLinks.ts";
import { TimelineConversationLinkContext, type TimelineConversationLinkContextValue } from "./threadContext.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const UUID_LOWER = "b0575585-8fc2-439d-b246-76b93df9ee41";
const UUID_UPPER = "B0575585-8FC2-439D-B246-76B93DF9EE41";
const UUID_OTHER = "11111111-2222-3333-4444-555555555555";
const ENV_ID = EnvironmentId.make("goat2-local");
const NOW = new Date("2026-11-30T00:00:00Z");

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  setGoat2Navigator(() => {});
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

async function renderAsync(node: ReturnType<typeof createElement>) {
  cleanup?.();
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  await act(async () => { root.render(node); });
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

function makeCard(id: string, title: string): ThreadCard {
  return {
    id,
    kind: "user",
    title,
    projectId: null,
    botId: null,
    parent: null,
    engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-5" }, runtimeMode: "full-access", cwd: "/repo" },
    engineRef: null,
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { running: 0, waiting: 0, total: 0 },
    followUpMode: "queue",
    archivedAt: null,
    updatedAt: "2026-11-30T00:00:00Z",
    epoch: 1,
    appliedSeq: 1,
    cardSeq: 1,
  } as unknown as ThreadCard;
}

function makeFakeHost(cards: Record<string, ThreadCard>) {
  const state = emptyState();
  Object.assign(state.cards, cards);
  const snapshot = { state, connection: "open" as const, fromCache: false, outbox: [], demo: null };
  return {
    getSnapshot: () => snapshot,
    subscribe: () => () => {},
    setDocumentHidden: () => {},
    watchForgeCapability: () => () => {},
  } as unknown as HostClient;
}

function makeSubagentLine(seq: number, overrides: Record<string, unknown>, at = "2026-11-30T00:00:00Z"): LogLine {
  const item = {
    id: `item-sa-${seq}`,
    type: "subagent",
    status: "completed",
    subagentId: "sa-native-1",
    origin: "provider_native",
    driver: "codex",
    providerInstanceId: "codex",
    childThreadId: null,
    title: "Worker",
    prompt: "Run task",
    progress: null,
    result: "Done",
    ...overrides,
  } as unknown as TurnItem;
  return { seq, at, type: "item.completed", runId: "r-1", item } as unknown as LogLine;
}

function renderMarkdown(
  text: string,
  options?: { cards?: Record<string, ThreadCard>; linkCtx?: TimelineConversationLinkContextValue; parseRawHtml?: boolean; withHost?: boolean },
) {
  let node: ReturnType<typeof createElement> = createElement(ChatMarkdown, {
    text,
    cwd: undefined,
    environmentId: ENV_ID,
    ...(options?.parseRawHtml !== undefined ? { parseRawHtml: options.parseRawHtml } : {}),
  });
  if (options?.linkCtx) {
    node = createElement(TimelineConversationLinkContext.Provider, { value: options.linkCtx }, node);
  }
  if (options?.withHost !== false) {
    node = createElement(
      HostProvider,
      { value: { client: makeFakeHost(options?.cards ?? {}), now: () => NOW, desktop: false, build: null } } as Parameters<typeof HostProvider>[0],
      node,
    );
  }
  return renderAsync(node);
}

describe("conversation://<uuid> parser seam (lib/threadLinks.ts)", () => {
  it("parses lowercase and uppercase conversation UUIDs and normalizes to lowercase", () => {
    expect(parseConversationLinkHref(`conversation://${UUID_LOWER}`)).toBe(UUID_LOWER);
    expect(parseConversationLinkHref(`conversation://${UUID_UPPER}`)).toBe(UUID_LOWER);
    expect(parseConversationLinkHref(`CONVERSATION://${UUID_UPPER}`)).toBe(UUID_LOWER);
    expect(parseThreadLinkHref(`conversation://${UUID_UPPER}`)).toBe(`conversation://${UUID_LOWER}`);
    expect(formatConversationLink(UUID_UPPER, "대화 보기")).toBe(`[대화 보기](conversation://${UUID_LOWER})`);
  });

  it("rejects invalid conversation URIs and unsafe schemes while keeping goat-thread://v1 working", () => {
    for (const href of [
      "conversation://not-a-uuid",
      "conversation://",
      `conversation://${UUID_LOWER}/extra`,
      `conversation://${UUID_LOWER}?foo=bar`,
      `conversation://${UUID_LOWER}#frag`,
      "conversation://b0575585-8fc2-439d-b246-76b93df9ee4g",
      "javascript:alert(1)",
      "data:text/html,<script>alert(1)</script>",
      "https://example.com",
    ]) {
      expect(parseConversationLinkHref(href), href).toBeNull();
      expect(parseThreadLinkHref(href), href).toBeNull();
    }
    expect(parseThreadLinkHref("goat-thread://v1/t-123")).toBe("t-123");
    expect(parseThreadLinkHref("t3-thread://v1/t-456")).toBe("t-456");
  });
});

describe("resolveConversationLink & extractConversationSubagents", () => {
  it("opens a matching subagent in the panel even when a card matches", () => {
    expect(
      resolveConversationLink({
        conversationId: UUID_UPPER,
        cards: { [UUID_LOWER]: makeCard(UUID_LOWER, "Worker 38") },
        subagents: [{ key: "native:1", origin: "provider_native", subagentId: UUID_LOWER, title: "Sub" }],
        canOpenAgentsPanel: true,
      }),
    ).toEqual({ kind: "subagent", agentKey: "native:1", title: "Sub" });
  });

  it("matches subagents ONLY by exact childThreadId -> childSessionId -> subagentId", () => {
    const entries: ConversationSubagentCandidate[] = [
      { key: "native:mention", origin: "provider_native", progress: `inspecting ${UUID_LOWER}`, title: "Mention" },
      { key: "native:exact-session", origin: "provider_native", childSessionId: UUID_UPPER, title: "Phase 2 Child" },
    ];
    expect(matchConversationSubagent(UUID_LOWER, entries)?.key).toBe("native:exact-session");

    expect(
      resolveConversationLink({
        conversationId: UUID_LOWER,
        cards: {},
        subagents: [{ key: "app:1", origin: "app_owned", childThreadId: UUID_LOWER, title: "App Worker", canOpen: true }],
        canOpenAgentsPanel: true,
      }),
    ).toEqual({ kind: "subagent", agentKey: "app:1", title: "App Worker" });

    expect(resolveConversationLink({ conversationId: UUID_LOWER, cards: {}, subagents: entries, canOpenAgentsPanel: true })).toEqual({
      kind: "subagent",
      agentKey: "native:exact-session",
      title: "Phase 2 Child",
    });

    expect(
      resolveConversationLink({
        conversationId: UUID_LOWER,
        cards: {},
        subagents: [{ key: "native:ag:1", origin: "provider_native", subagentId: UUID_UPPER, title: "Antigravity Worker" }],
        canOpenAgentsPanel: true,
      }),
    ).toEqual({ kind: "subagent", agentKey: "native:ag:1", title: "Antigravity Worker" });
  });

  it("never matches quoted UUIDs in task/title/progress/summary or partial IDs (falls through to Agents panel or toast)", () => {
    const quotedEntries: ConversationSubagentCandidate[] = [
      {
        key: "native:t-parent:codex:sa-quoted-1",
        origin: "provider_native",
        subagentId: `prefix-${UUID_LOWER}-suffix`,
        childSessionId: `session:${UUID_LOWER}`,
        childThreadId: `thread-${UUID_LOWER}`,
        title: `Review ${UUID_LOWER}`,
        task: `Inspect previous agent conversation://${UUID_LOWER} and compare diffs`,
        progress: `quoting ${UUID_UPPER} in status`,
        summary: `referenced ${UUID_LOWER}`,
      },
      { key: UUID_LOWER, origin: "provider_native", subagentId: "sa-other", title: "Key-only candidate without exact id match" },
    ];

    expect(matchConversationSubagent(UUID_LOWER, quotedEntries)).toBeNull();
    expect(resolveConversationLink({ conversationId: UUID_LOWER, cards: {}, subagents: quotedEntries, canOpenAgentsPanel: true })).toEqual({ kind: "agents_panel" });
    expect(resolveConversationLink({ conversationId: UUID_LOWER, cards: {}, subagents: quotedEntries, canOpenAgentsPanel: false })).toEqual({ kind: "unlinked" });
  });

  it("enriches provided subagent entries with progress and Phase 2 child_session_id from raw timeline items", () => {
    const lines = [
      makeSubagentLine(1, { child_session_id: UUID_UPPER, title: "Research Worker", prompt: "Investigate links", progress: `running ${UUID_OTHER}` }),
    ];
    const provided: ConversationSubagentCandidate[] = [
      { key: "native:proj:1", origin: "provider_native", itemId: "item-sa-1", subagentId: "sa-native-1", title: "Research Worker" },
    ];
    const merged = extractConversationSubagents(lines, undefined, provided);
    expect(merged).toHaveLength(1);
    expect(merged[0]?.key).toBe("native:proj:1");
    expect(merged[0]?.childSessionId).toBe(UUID_UPPER);
    expect(merged[0]?.progress).toBe(`running ${UUID_OTHER}`);
    expect(resolveConversationLink({ conversationId: UUID_LOWER, cards: {}, subagents: merged, canOpenAgentsPanel: true })).toEqual({
      kind: "subagent",
      agentKey: "native:proj:1",
      title: "Research Worker",
    });
  });

  it("falls back to opening the Agents panel when the thread has subagents, else returns unlinked", () => {
    const other: ConversationSubagentCandidate[] = [{ key: "native:other", origin: "provider_native", subagentId: UUID_OTHER, title: "Other" }];
    expect(resolveConversationLink({ conversationId: UUID_LOWER, cards: {}, subagents: other, canOpenAgentsPanel: true })).toEqual({ kind: "agents_panel" });
    expect(resolveConversationLink({ conversationId: UUID_LOWER, cards: {}, subagents: other, canOpenAgentsPanel: false })).toEqual({ kind: "unlinked" });
    expect(resolveConversationLink({ conversationId: UUID_LOWER, cards: {}, subagents: [], canOpenAgentsPanel: true })).toEqual({ kind: "unlinked" });
  });

  it("groups multi-item native subagents onto P3-A canonical keys without duplicate raw-id candidates", () => {
    const lines = [
      makeSubagentLine(1, { threadId: "t-parent", status: "running", subagentId: "sa-worker-1", child_session_id: UUID_UPPER, title: "Worker 1", prompt: "Run audit", progress: `started session ${UUID_LOWER}`, result: null }),
      makeSubagentLine(2, { threadId: "t-parent", status: "completed", subagentId: "sa-worker-1", title: "Worker 1", prompt: "Run audit", progress: "finished", result: "All checks green" }, "2026-11-30T00:00:05Z"),
    ];
    const provided: ConversationSubagentCandidate[] = [
      { key: "native:t-parent:codex:sa-worker-1", origin: "provider_native", parentThreadId: "t-parent", driver: "codex", itemId: "item-sa-2", subagentId: "sa-worker-1", title: "Worker 1" },
    ];

    const mergedWithProvided = extractConversationSubagents(lines, undefined, provided);
    expect(mergedWithProvided).toHaveLength(1);
    expect(mergedWithProvided[0]?.key).toBe("native:t-parent:codex:sa-worker-1");
    expect(mergedWithProvided[0]?.childSessionId).toBe(UUID_UPPER);
    expect(mergedWithProvided[0]?.progress).toContain(UUID_LOWER);
    expect(mergedWithProvided[0]?.progress).toContain("finished");
    expect(mergedWithProvided[0]?.summary).toBe("All checks green");

    const mergedRawOnly = extractConversationSubagents(lines, undefined, undefined);
    expect(mergedRawOnly).toHaveLength(1);
    expect(mergedRawOnly[0]?.key).toBe("native:t-parent:codex:sa-worker-1");
    expect(mergedRawOnly[0]?.childSessionId).toBe(UUID_UPPER);

    const appLine = makeSubagentLine(3, { id: "item-app-1", threadId: "t-parent", subagentId: "sa-app-1", origin: "app_owned", childThreadId: UUID_LOWER, title: "App Worker", prompt: "Build feature" }, "2026-11-30T00:00:06Z");
    const mergedApp = extractConversationSubagents([appLine], undefined, undefined);
    expect(mergedApp).toHaveLength(1);
    expect(mergedApp[0]?.key).toBe(`thread:${UUID_LOWER}`);
  });

  it("does not force an uncarded provider_native childThreadId into kind:thread when canOpenAgentsPanel is false (e.g. Side Chat)", () => {
    const subagents: ConversationSubagentCandidate[] = [
      { key: `native:t-parent:codex:${UUID_LOWER}`, origin: "provider_native", parentThreadId: "t-parent", subagentId: UUID_LOWER, childThreadId: "uncarded-native-child", title: "Native Subagent" },
    ];
    expect(resolveConversationLink({ conversationId: UUID_LOWER, cards: {}, subagents, canOpenAgentsPanel: false })).toEqual({ kind: "unlinked" });
    expect(resolveConversationLink({ conversationId: UUID_LOWER, cards: {}, subagents, canOpenAgentsPanel: true })).toEqual({
      kind: "subagent",
      agentKey: `native:t-parent:codex:${UUID_LOWER}`,
      title: "Native Subagent",
    });
  });

  it("guards against prototype-chain keys in findCardById and does not false-match parentThreadId inside native keys", () => {
    for (const protoKey of ["constructor", "toString", "valueOf", "__proto__"]) {
      expect(
        resolveConversationLink({
          conversationId: protoKey,
          cards: {},
          subagents: [{ key: "native:t-parent:codex:sa-proto", origin: "provider_native", subagentId: protoKey, childThreadId: protoKey, title: "Proto Subagent" }],
          canOpenAgentsPanel: false,
        }),
      ).toEqual({ kind: "unlinked" });
    }

    const childEntries: ConversationSubagentCandidate[] = [
      { key: `native:${UUID_LOWER}:codex:${UUID_OTHER}`, origin: "provider_native", parentThreadId: UUID_LOWER, driver: "codex", subagentId: UUID_OTHER, title: "Child Worker" },
    ];
    expect(matchConversationSubagent(UUID_LOWER, childEntries)).toBeNull();
    expect(matchConversationSubagent(UUID_OTHER, childEntries)?.key).toBe(`native:${UUID_LOWER}:codex:${UUID_OTHER}`);
  });
});

describe("ChatMarkdown conversation://<uuid> rendering & click resolution", () => {
  it("renders valid conversation links as clickable chips while preserving code blocks, invalid schemes, goat-thread, and https links", async () => {
    const markdown = [
      `Worker done ([b0575585](conversation://${UUID_LOWER})) and [대화 보기](conversation://${UUID_UPPER}).`,
      "",
      "Invalid: [bad](conversation://not-a-uuid) and [xss](javascript:alert(1)) and [data](data:text/html,boom).",
      "",
      `Inline code: \`conversation://${UUID_LOWER}\``,
      "",
      "```md",
      `[fenced](conversation://${UUID_LOWER})`,
      "```",
      "",
      "Existing: [Thread](goat-thread://v1/t-linked) and [Docs](https://example.com/guide).",
    ].join("\n");

    const host = await renderMarkdown(markdown, { cards: { "t-linked": makeCard("t-linked", "Existing GOAT Thread") } });
    const convButtons = [...host.querySelectorAll<HTMLButtonElement>("[data-markdown-conversation-link]")];
    expect(convButtons).toHaveLength(2);
    expect(convButtons[0]?.getAttribute("data-markdown-conversation-link")).toBe(UUID_LOWER);
    expect(convButtons[0]?.textContent).toBe("b0575585");
    expect(convButtons[0]?.getAttribute("data-markdown-copy")).toBe(`[b0575585](conversation://${UUID_LOWER})`);
    expect(convButtons[1]?.getAttribute("data-markdown-conversation-link")).toBe(UUID_LOWER);
    expect(convButtons[1]?.textContent).toBe("대화 보기");
    expect(convButtons[1]?.getAttribute("data-markdown-copy")).toBe(`[대화 보기](conversation://${UUID_LOWER})`);

    for (const a of host.querySelectorAll<HTMLAnchorElement>("a")) {
      const href = (a.getAttribute("href") ?? "").toLowerCase();
      expect(href).not.toContain("javascript:");
      expect(href).not.toContain("data:");
      expect(href).not.toContain("conversation://");
    }

    const codeTexts = [...host.querySelectorAll("code")].map((el) => el.textContent ?? "");
    expect(codeTexts.some((t) => t === `conversation://${UUID_LOWER}`)).toBe(true);
    expect(codeTexts.some((t) => t.includes(`[fenced](conversation://${UUID_LOWER})`))).toBe(true);

    expect(host.querySelector<HTMLButtonElement>('[data-markdown-thread-link="t-linked"]')?.textContent).toBe("Existing GOAT Thread");
    expect(host.querySelector<HTMLAnchorElement>('a[href="https://example.com/guide"]')?.textContent).toBe("Docs");
  });

  it("handles parseRawHtml=false and missing HostProvider without crashing", async () => {
    const toastSpy = vi.spyOn(toastManager, "add").mockImplementation(() => "" as never);
    const host = await renderMarkdown(
      `[Worker](conversation://${UUID_UPPER}) and [](conversation://${UUID_LOWER}) and [bad](conversation://nope)`,
      { parseRawHtml: false, withHost: false },
    );

    const buttons = [...host.querySelectorAll<HTMLButtonElement>("[data-markdown-conversation-link]")];
    expect(buttons).toHaveLength(2);
    expect(buttons[0]?.textContent).toBe("Worker");
    expect(buttons[1]?.textContent).toBe("b0575585");
    expect(buttons[1]?.textContent).not.toContain("conversation://");

    act(() => buttons[0]!.click());
    expect(toastSpy).toHaveBeenCalledWith({ type: "info", title: "Subagent conversation isn't linked on this thread yet." });
  });

  it("clicks resolve to matching thread, matching subagent, right-panel Agents tab fallback, or calm info toast", async () => {
    const toastSpy = vi.spyOn(toastManager, "add").mockImplementation(() => "" as never);
    const onOpenThread = vi.fn();
    const onOpenAgentsPanel = vi.fn();

    // 1. Matching real thread card -> calls onOpenThread directly.
    let host = await renderMarkdown(`[대화 보기](conversation://${UUID_UPPER})`, {
      cards: { [UUID_LOWER]: makeCard(UUID_LOWER, "Matched Thread") },
      linkCtx: { subagents: [], onOpenThread, onOpenAgentsPanel },
    });
    act(() => host.querySelector<HTMLButtonElement>("[data-markdown-conversation-link]")!.click());
    expect(onOpenThread).toHaveBeenCalledWith(UUID_LOWER);
    expect(onOpenAgentsPanel).not.toHaveBeenCalled();
    expect(toastSpy).not.toHaveBeenCalled();

    // 2. Matching native subagent -> calls onOpenAgentsPanel with agent key.
    onOpenThread.mockClear();
    host = await renderMarkdown(`([b0575585](conversation://${UUID_LOWER}))`, {
      linkCtx: { subagents: [{ key: "native:ag-1", origin: "provider_native", subagentId: UUID_LOWER, title: "Worker 1" }], onOpenThread, onOpenAgentsPanel },
    });
    act(() => host.querySelector<HTMLButtonElement>("[data-markdown-conversation-link]")!.click());
    expect(onOpenAgentsPanel).toHaveBeenCalledWith("native:ag-1");
    expect(onOpenThread).not.toHaveBeenCalled();
    expect(toastSpy).not.toHaveBeenCalled();

    // 3. Thread has other subagents -> opens Agents tab fallback.
    onOpenAgentsPanel.mockClear();
    host = await renderMarkdown(`[대화 보기](conversation://${UUID_LOWER})`, {
      linkCtx: { subagents: [{ key: "native:other", origin: "provider_native", subagentId: UUID_OTHER, title: "Other" }], onOpenThread, onOpenAgentsPanel },
    });
    act(() => host.querySelector<HTMLButtonElement>("[data-markdown-conversation-link]")!.click());
    expect(onOpenAgentsPanel).toHaveBeenCalledWith();
    expect(toastSpy).not.toHaveBeenCalled();

    // 4. Unlinked context -> calm info toast.
    onOpenAgentsPanel.mockClear();
    host = await renderMarkdown(`[대화 보기](conversation://${UUID_LOWER})`, {
      linkCtx: { subagents: [], onOpenThread, onOpenAgentsPanel },
    });
    act(() => host.querySelector<HTMLButtonElement>("[data-markdown-conversation-link]")!.click());
    expect(onOpenThread).not.toHaveBeenCalled();
    expect(onOpenAgentsPanel).not.toHaveBeenCalled();
    expect(toastSpy).toHaveBeenCalledWith({ type: "info", title: "Subagent conversation isn't linked on this thread yet." });
  });

  it("V1BotMarkdown renders conversation://<uuid> chips interactively and navigates when a matching card exists", async () => {
    const navigated: Array<{ to?: string }> = [];
    setGoat2Navigator((options) => { navigated.push({ ...(options.to ? { to: options.to } : {}) }); });
    const client = makeFakeHost({ [UUID_LOWER]: makeCard(UUID_LOWER, "Bot Worker") });

    const host = await renderAsync(
      createElement(
        HostProvider,
        { value: { client, now: () => NOW, desktop: false, build: null } } as Parameters<typeof HostProvider>[0],
        createElement(V1BotMarkdown, { text: `Completed ([b0575585](conversation://${UUID_UPPER}))` }),
      ),
    );
    const btn = host.querySelector<HTMLButtonElement>(`[data-markdown-conversation-link="${UUID_LOWER}"]`);
    expect(btn?.textContent).toBe("b0575585");
    act(() => btn!.click());
    expect(navigated).toEqual([{ to: `/goat2-local/${UUID_LOWER}` }]);
  });

  it("strips invalid raw HTML conversation:// links (including leading whitespace) and formats uppercase autolinks cleanly", async () => {
    const markdown = [
      'Raw invalid: <a href="conversation://not-a-uuid">bad1</a> and <a href=" conversation://not-a-uuid">bad2</a>.',
      "",
      `Uppercase autolink: <CONVERSATION://${UUID_UPPER}> and uncarded <CONVERSATION://${UUID_OTHER.toUpperCase()}>.`,
    ].join("\n");

    const host = await renderMarkdown(markdown, { cards: { [UUID_LOWER]: makeCard(UUID_LOWER, "Resolved Subagent Title") } });
    for (const a of host.querySelectorAll<HTMLAnchorElement>("a")) {
      expect((a.getAttribute("href") ?? "").toLowerCase()).not.toContain("conversation:");
    }

    const convButtons = [...host.querySelectorAll<HTMLButtonElement>("[data-markdown-conversation-link]")];
    expect(convButtons).toHaveLength(2);
    expect(convButtons[0]?.getAttribute("data-markdown-conversation-link")).toBe(UUID_LOWER);
    expect(convButtons[0]?.textContent).toBe("Resolved Subagent Title");
    expect(convButtons[1]?.getAttribute("data-markdown-conversation-link")).toBe(UUID_OTHER);
    expect(convButtons[1]?.textContent).toBe(UUID_OTHER.slice(0, 8));
  });
});
