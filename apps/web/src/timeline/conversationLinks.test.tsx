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
import {
  formatConversationLink,
  parseConversationLinkHref,
  parseThreadLinkHref,
} from "../runtime-overrides/shared/threadLinks.ts";
import { V1BotMarkdown } from "../BotMarkdown.tsx";
import {
  CONVERSATION_UNLINKED_TOAST_TITLE,
  extractConversationSubagents,
  matchConversationSubagent,
  resolveConversationLink,
  type ConversationSubagentCandidate,
} from "./conversationLinks.ts";
import {
  TimelineConversationLinkContext,
  type TimelineConversationLinkContextValue,
} from "./threadContext.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const UUID_LOWER = "b0575585-8fc2-439d-b246-76b93df9ee41";
const UUID_UPPER = "B0575585-8FC2-439D-B246-76B93DF9EE41";
const UUID_OTHER = "11111111-2222-3333-4444-555555555555";
const ENV_ID = EnvironmentId.make("goat2-local");

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  setGoat2Navigator(() => {});
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

async function renderAsync(node: ReturnType<typeof createElement>) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  await act(async () => {
    root.render(node);
  });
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
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-5" },
      runtimeMode: "full-access",
      cwd: "/repo",
    },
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
  for (const [id, card] of Object.entries(cards)) {
    state.cards[id] = card;
  }
  const snapshot = { state, connection: "open" as const, fromCache: false, outbox: [], demo: null };
  return {
    getSnapshot: () => snapshot,
    subscribe: () => () => {},
    setDocumentHidden: () => {},
    watchForgeCapability: () => () => {},
  } as unknown as HostClient;
}

describe("conversation://<uuid> parser seam (@goat2/shared/threadLinks)", () => {
  it("parses lowercase and uppercase conversation UUIDs and normalizes to lowercase", () => {
    expect(parseConversationLinkHref(`conversation://${UUID_LOWER}`)).toBe(UUID_LOWER);
    expect(parseConversationLinkHref(`conversation://${UUID_UPPER}`)).toBe(UUID_LOWER);
    expect(parseConversationLinkHref(`CONVERSATION://${UUID_UPPER}`)).toBe(UUID_LOWER);

    expect(parseThreadLinkHref(`conversation://${UUID_UPPER}`)).toBe(`conversation://${UUID_LOWER}`);
    expect(formatConversationLink(UUID_UPPER, "대화 보기")).toBe(
      `[대화 보기](conversation://${UUID_LOWER})`,
    );
  });

  it("rejects invalid conversation URIs and unsafe schemes while keeping goat-thread://v1 working", () => {
    const invalid = [
      "conversation://not-a-uuid",
      "conversation://",
      `conversation://${UUID_LOWER}/extra`,
      `conversation://${UUID_LOWER}?foo=bar`,
      `conversation://${UUID_LOWER}#frag`,
      "conversation://b0575585-8fc2-439d-b246-76b93df9ee4g",
      "javascript:alert(1)",
      "data:text/html,<script>alert(1)</script>",
      "https://example.com",
    ];
    for (const href of invalid) {
      expect(parseConversationLinkHref(href), href).toBeNull();
      expect(parseThreadLinkHref(href), href).toBeNull();
    }

    expect(parseThreadLinkHref("goat-thread://v1/t-123")).toBe("t-123");
    expect(parseThreadLinkHref("t3-thread://v1/t-456")).toBe("t-456");
  });
});

describe("resolveConversationLink & extractConversationSubagents", () => {
  it("opens a matching subagent in the panel even when a card matches", () => {
    const res = resolveConversationLink({
      conversationId: UUID_UPPER,
      cards: { [UUID_LOWER]: makeCard(UUID_LOWER, "Worker 38") },
      subagents: [{ key: "native:1", origin: "provider_native", subagentId: UUID_LOWER, title: "Sub" }],
      canOpenAgentsPanel: true,
    });
    expect(res).toEqual({ kind: "subagent", agentKey: "native:1", title: "Sub" });
  });

  it("matches subagents ONLY by exact childThreadId -> childSessionId -> subagentId", () => {
    const entries: ConversationSubagentCandidate[] = [
      { key: "native:mention", origin: "provider_native", progress: `inspecting ${UUID_LOWER}`, title: "Mention" },
      { key: "native:exact-session", origin: "provider_native", childSessionId: UUID_UPPER, title: "Phase 2 Child" },
    ];
    expect(matchConversationSubagent(UUID_LOWER, entries)?.key).toBe("native:exact-session");

    const byChildThread = resolveConversationLink({
      conversationId: UUID_LOWER,
      cards: {},
      subagents: [{ key: "app:1", origin: "app_owned", childThreadId: UUID_LOWER, title: "App Worker", canOpen: true }],
      canOpenAgentsPanel: true,
    });
    expect(byChildThread).toEqual({ kind: "subagent", agentKey: "app:1", title: "App Worker" });

    const byChildSession = resolveConversationLink({
      conversationId: UUID_LOWER,
      cards: {},
      subagents: entries,
      canOpenAgentsPanel: true,
    });
    expect(byChildSession).toEqual({
      kind: "subagent",
      agentKey: "native:exact-session",
      title: "Phase 2 Child",
    });

    const bySubagentId = resolveConversationLink({
      conversationId: UUID_LOWER,
      cards: {},
      subagents: [{ key: "native:ag:1", origin: "provider_native", subagentId: UUID_UPPER, title: "Antigravity Worker" }],
      canOpenAgentsPanel: true,
    });
    expect(bySubagentId).toEqual({
      kind: "subagent",
      agentKey: "native:ag:1",
      title: "Antigravity Worker",
    });
  });

  it("never matches quoted UUIDs in task/title/progress/summary or partial IDs (falls through to Agents panel or toast)", () => {
    const quotedEntries: ConversationSubagentCandidate[] = [
      {
        key: `native:t-parent:codex:sa-quoted-1`,
        origin: "provider_native",
        subagentId: `prefix-${UUID_LOWER}-suffix`,
        childSessionId: `session:${UUID_LOWER}`,
        childThreadId: `thread-${UUID_LOWER}`,
        title: `Review ${UUID_LOWER}`,
        task: `Inspect previous agent conversation://${UUID_LOWER} and compare diffs`,
        progress: `quoting ${UUID_UPPER} in status`,
        summary: `referenced ${UUID_LOWER}`,
      },
      {
        key: UUID_LOWER,
        origin: "provider_native",
        subagentId: "sa-other",
        title: "Key-only candidate without exact id match",
      },
    ];

    expect(matchConversationSubagent(UUID_LOWER, quotedEntries)).toBeNull();

    expect(
      resolveConversationLink({
        conversationId: UUID_LOWER,
        cards: {},
        subagents: quotedEntries,
        canOpenAgentsPanel: true,
      }),
    ).toEqual({ kind: "agents_panel" });

    expect(
      resolveConversationLink({
        conversationId: UUID_LOWER,
        cards: {},
        subagents: quotedEntries,
        canOpenAgentsPanel: false,
      }),
    ).toEqual({ kind: "unlinked" });
  });

  it("enriches provided subagent entries with progress and Phase 2 child_session_id from raw timeline items", () => {
    const subagentItem = {
      id: "item-sa-1",
      type: "subagent",
      status: "completed",
      subagentId: "sa-native-1",
      origin: "provider_native",
      driver: "codex",
      providerInstanceId: "codex",
      childThreadId: null,
      child_session_id: UUID_UPPER,
      title: "Research Worker",
      prompt: "Investigate links",
      progress: `running ${UUID_OTHER}`,
      result: "Done",
    } as unknown as TurnItem;
    const lines: LogLine[] = [
      {
        seq: 1,
        at: "2026-11-30T00:00:00Z",
        type: "item.completed",
        runId: "r-1",
        item: subagentItem,
      } as unknown as LogLine,
    ];
    const provided: ConversationSubagentCandidate[] = [
      { key: "native:proj:1", origin: "provider_native", itemId: "item-sa-1", subagentId: "sa-native-1", title: "Research Worker" },
    ];
    const merged = extractConversationSubagents(lines, undefined, provided);
    expect(merged).toHaveLength(1);
    expect(merged[0]?.key).toBe("native:proj:1");
    expect(merged[0]?.childSessionId).toBe(UUID_UPPER);
    expect(merged[0]?.progress).toBe(`running ${UUID_OTHER}`);

    const res = resolveConversationLink({
      conversationId: UUID_LOWER,
      cards: {},
      subagents: merged,
      canOpenAgentsPanel: true,
    });
    expect(res).toEqual({ kind: "subagent", agentKey: "native:proj:1", title: "Research Worker" });
  });

  it("falls back to opening the Agents panel when the thread has subagents, else returns unlinked", () => {
    const panelFallback = resolveConversationLink({
      conversationId: UUID_LOWER,
      cards: {},
      subagents: [{ key: "native:other", origin: "provider_native", subagentId: UUID_OTHER, title: "Other" }],
      canOpenAgentsPanel: true,
    });
    expect(panelFallback).toEqual({ kind: "agents_panel" });

    const noPanel = resolveConversationLink({
      conversationId: UUID_LOWER,
      cards: {},
      subagents: [{ key: "native:other", origin: "provider_native", subagentId: UUID_OTHER, title: "Other" }],
      canOpenAgentsPanel: false,
    });
    expect(noPanel).toEqual({ kind: "unlinked" });

    const noSubagents = resolveConversationLink({
      conversationId: UUID_LOWER,
      cards: {},
      subagents: [],
      canOpenAgentsPanel: true,
    });
    expect(noSubagents).toEqual({ kind: "unlinked" });
  });

  it("groups multi-item native subagents onto P3-A canonical keys without duplicate raw-id candidates", () => {
    const itemEarly = {
      id: "item-sa-1",
      threadId: "t-parent",
      type: "subagent",
      status: "running",
      subagentId: "sa-worker-1",
      origin: "provider_native",
      driver: "codex",
      providerInstanceId: "codex",
      childThreadId: null,
      child_session_id: UUID_UPPER,
      title: "Worker 1",
      prompt: "Run audit",
      progress: `started session ${UUID_LOWER}`,
      result: null,
    } as unknown as TurnItem;
    const itemFinal = {
      id: "item-sa-2",
      threadId: "t-parent",
      type: "subagent",
      status: "completed",
      subagentId: "sa-worker-1",
      origin: "provider_native",
      driver: "codex",
      providerInstanceId: "codex",
      childThreadId: null,
      title: "Worker 1",
      prompt: "Run audit",
      progress: "finished",
      result: "All checks green",
    } as unknown as TurnItem;
    const lines: LogLine[] = [
      { seq: 1, at: "2026-11-30T00:00:00Z", type: "item.completed", runId: "r-1", item: itemEarly } as unknown as LogLine,
      { seq: 2, at: "2026-11-30T00:00:05Z", type: "item.completed", runId: "r-1", item: itemFinal } as unknown as LogLine,
    ];

    // With P3-A providedSubagents: ALL raw items for sa-worker-1 are consumed onto the canonical entry (no duplicate raw-id candidate).
    const provided: ConversationSubagentCandidate[] = [
      {
        key: "native:t-parent:codex:sa-worker-1",
        origin: "provider_native",
        parentThreadId: "t-parent",
        driver: "codex",
        itemId: "item-sa-2",
        subagentId: "sa-worker-1",
        title: "Worker 1",
      },
    ];
    const mergedWithProvided = extractConversationSubagents(lines, undefined, provided);
    expect(mergedWithProvided).toHaveLength(1);
    expect(mergedWithProvided[0]?.key).toBe("native:t-parent:codex:sa-worker-1");
    expect(mergedWithProvided[0]?.childSessionId).toBe(UUID_UPPER);
    expect(mergedWithProvided[0]?.progress).toContain(UUID_LOWER);
    expect(mergedWithProvided[0]?.progress).toContain("finished");
    expect(mergedWithProvided[0]?.summary).toBe("All checks green");

    // Without providedSubagents: raw items collapse into one entry with canonical P3-A native key.
    const mergedRawOnly = extractConversationSubagents(lines, undefined, undefined);
    expect(mergedRawOnly).toHaveLength(1);
    expect(mergedRawOnly[0]?.key).toBe("native:t-parent:codex:sa-worker-1");
    expect(mergedRawOnly[0]?.childSessionId).toBe(UUID_UPPER);

    // App-owned raw item emits canonical P3-A `thread:<childThreadId>` key.
    const appOwnedItem = {
      id: "item-app-1",
      threadId: "t-parent",
      type: "subagent",
      status: "completed",
      subagentId: "sa-app-1",
      origin: "app_owned",
      driver: "codex",
      providerInstanceId: "codex",
      childThreadId: UUID_LOWER,
      title: "App Worker",
      prompt: "Build feature",
      progress: null,
      result: "Done",
    } as unknown as TurnItem;
    const mergedApp = extractConversationSubagents(
      [{ seq: 3, at: "2026-11-30T00:00:06Z", type: "item.completed", runId: "r-1", item: appOwnedItem } as unknown as LogLine],
      undefined,
      undefined,
    );
    expect(mergedApp).toHaveLength(1);
    expect(mergedApp[0]?.key).toBe(`thread:${UUID_LOWER}`);
  });

  it("does not force an uncarded provider_native childThreadId into kind:thread when canOpenAgentsPanel is false (e.g. Side Chat)", () => {
    const res = resolveConversationLink({
      conversationId: UUID_LOWER,
      cards: {},
      subagents: [
        {
          key: `native:t-parent:codex:${UUID_LOWER}`,
          origin: "provider_native",
          parentThreadId: "t-parent",
          subagentId: UUID_LOWER,
          childThreadId: "uncarded-native-child",
          title: "Native Subagent",
        },
      ],
      canOpenAgentsPanel: false,
    });
    expect(res).toEqual({ kind: "unlinked" });

    // When canOpenAgentsPanel is true, the uncarded provider_native subagent selects in the Agents panel instead of navigating to a missing thread.
    const resWithPanel = resolveConversationLink({
      conversationId: UUID_LOWER,
      cards: {},
      subagents: [
        {
          key: `native:t-parent:codex:${UUID_LOWER}`,
          origin: "provider_native",
          parentThreadId: "t-parent",
          subagentId: UUID_LOWER,
          childThreadId: "uncarded-native-child",
          title: "Native Subagent",
        },
      ],
      canOpenAgentsPanel: true,
    });
    expect(resWithPanel).toEqual({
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
          subagents: [
            {
              key: "native:t-parent:codex:sa-proto",
              origin: "provider_native",
              subagentId: protoKey,
              childThreadId: protoKey,
              title: "Proto Subagent",
            },
          ],
          canOpenAgentsPanel: false,
        }),
      ).toEqual({ kind: "unlinked" });
    }

    // Parent thread UUID embedded in P3-A's `native:<parentThreadId>:<driver>:<subagentId>` key must NOT false-match a child.
    const childEntries: ConversationSubagentCandidate[] = [
      {
        key: `native:${UUID_LOWER}:codex:${UUID_OTHER}`,
        origin: "provider_native",
        parentThreadId: UUID_LOWER,
        driver: "codex",
        subagentId: UUID_OTHER,
        title: "Child Worker",
      },
    ];
    expect(matchConversationSubagent(UUID_LOWER, childEntries)).toBeNull();
    expect(matchConversationSubagent(UUID_OTHER, childEntries)?.key).toBe(
      `native:${UUID_LOWER}:codex:${UUID_OTHER}`,
    );
  });
});

describe("ChatMarkdown conversation://<uuid> rendering & click resolution", () => {
  it("renders valid conversation links as clickable chips while preserving code blocks, invalid schemes, goat-thread, and https links", async () => {
    const client = makeFakeHost({
      "t-linked": makeCard("t-linked", "Existing GOAT Thread"),
    });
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

    const host = await renderAsync(
      createElement(
        HostProvider,
        { value: { client, now: () => new Date(), desktop: false, build: null } } as Parameters<typeof HostProvider>[0],
        createElement(ChatMarkdown, {
          text: markdown,
          cwd: undefined,
          environmentId: ENV_ID,
        }),
      ),
    );

    const convButtons = [...host.querySelectorAll<HTMLButtonElement>("[data-markdown-conversation-link]")];
    expect(convButtons).toHaveLength(2);
    expect(convButtons[0]?.getAttribute("data-markdown-conversation-link")).toBe(UUID_LOWER);
    expect(convButtons[0]?.textContent).toBe("b0575585");
    expect(convButtons[0]?.getAttribute("data-markdown-copy")).toBe(
      `[b0575585](conversation://${UUID_LOWER})`,
    );
    expect(convButtons[1]?.getAttribute("data-markdown-conversation-link")).toBe(UUID_LOWER);
    expect(convButtons[1]?.textContent).toBe("대화 보기");
    expect(convButtons[1]?.getAttribute("data-markdown-copy")).toBe(
      `[대화 보기](conversation://${UUID_LOWER})`,
    );

    // Invalid conversation://not-a-uuid, javascript:, and data: links must never produce executable hrefs.
    const anchors = [...host.querySelectorAll<HTMLAnchorElement>("a")];
    for (const a of anchors) {
      const href = a.getAttribute("href") ?? "";
      expect(href.toLowerCase()).not.toContain("javascript:");
      expect(href.toLowerCase()).not.toContain("data:");
      expect(href.toLowerCase()).not.toContain("conversation://");
    }

    // Inline code and fenced code remain untouched literal code text.
    const inlineCodeTexts = [...host.querySelectorAll("code")].map((el) => el.textContent ?? "");
    expect(inlineCodeTexts.some((t) => t === `conversation://${UUID_LOWER}`)).toBe(true);
    expect(inlineCodeTexts.some((t) => t.includes(`[fenced](conversation://${UUID_LOWER})`))).toBe(true);

    // Existing goat-thread://v1/... and https://... links continue working identically.
    const threadBtn = host.querySelector<HTMLButtonElement>('[data-markdown-thread-link="t-linked"]');
    expect(threadBtn).not.toBeNull();
    expect(threadBtn?.textContent).toBe("Existing GOAT Thread");

    const httpsLink = host.querySelector<HTMLAnchorElement>('a[href="https://example.com/guide"]');
    expect(httpsLink).not.toBeNull();
    expect(httpsLink?.textContent).toBe("Docs");
  });

  it("handles parseRawHtml=false and missing HostProvider without crashing", async () => {
    const toastSpy = vi.spyOn(toastManager, "add").mockImplementation(() => "" as never);
    const host = await renderAsync(
      createElement(ChatMarkdown, {
        text: `[Worker](conversation://${UUID_UPPER}) and [](conversation://${UUID_LOWER}) and [bad](conversation://nope)`,
        cwd: undefined,
        environmentId: ENV_ID,
        parseRawHtml: false,
      }),
    );

    const buttons = [...host.querySelectorAll<HTMLButtonElement>("[data-markdown-conversation-link]")];
    expect(buttons).toHaveLength(2);
    expect(buttons[0]?.textContent).toBe("Worker");
    expect(buttons[1]?.textContent).toBe("b0575585");
    expect(buttons[1]?.textContent).not.toContain("conversation://");

    act(() => buttons[0]!.click());
    expect(toastSpy).toHaveBeenCalledWith({
      type: "info",
      title: CONVERSATION_UNLINKED_TOAST_TITLE,
    });
  });

  it("clicks resolve to matching thread, matching subagent, right-panel Agents tab fallback, or calm info toast", async () => {
    const toastSpy = vi.spyOn(toastManager, "add").mockImplementation(() => "" as never);
    const onOpenThread = vi.fn();
    const onOpenAgentsPanel = vi.fn();

    // 1. Matching real thread card -> calls onOpenThread directly.
    const hostWithCard = await renderAsync(
      createElement(
        HostProvider,
        {
          value: {
            client: makeFakeHost({ [UUID_LOWER]: makeCard(UUID_LOWER, "Matched Thread") }),
            now: () => new Date(),
            desktop: false,
            build: null,
          },
        } as Parameters<typeof HostProvider>[0],
        createElement(
          TimelineConversationLinkContext.Provider,
          { value: { subagents: [], onOpenThread, onOpenAgentsPanel } satisfies TimelineConversationLinkContextValue },
          createElement(ChatMarkdown, {
            text: `[대화 보기](conversation://${UUID_UPPER})`,
            cwd: undefined,
            environmentId: ENV_ID,
          }),
        ),
      ),
    );
    act(() => hostWithCard.querySelector<HTMLButtonElement>("[data-markdown-conversation-link]")!.click());
    expect(onOpenThread).toHaveBeenCalledWith(UUID_LOWER);
    expect(onOpenAgentsPanel).not.toHaveBeenCalled();
    expect(toastSpy).not.toHaveBeenCalled();

    // 2. Matching native subagent -> calls onOpenAgentsPanel with agent key.
    cleanup?.();
    onOpenThread.mockClear();
    onOpenAgentsPanel.mockClear();
    const hostWithSubagent = await renderAsync(
      createElement(
        HostProvider,
        { value: { client: makeFakeHost({}), now: () => new Date(), desktop: false, build: null } } as Parameters<typeof HostProvider>[0],
        createElement(
          TimelineConversationLinkContext.Provider,
          {
            value: {
              subagents: [{ key: "native:ag-1", origin: "provider_native", subagentId: UUID_LOWER, title: "Worker 1" }],
              onOpenThread,
              onOpenAgentsPanel,
            },
          },
          createElement(ChatMarkdown, {
            text: `([b0575585](conversation://${UUID_LOWER}))`,
            cwd: undefined,
            environmentId: ENV_ID,
          }),
        ),
      ),
    );
    act(() => hostWithSubagent.querySelector<HTMLButtonElement>("[data-markdown-conversation-link]")!.click());
    expect(onOpenAgentsPanel).toHaveBeenCalledWith("native:ag-1");
    expect(onOpenThread).not.toHaveBeenCalled();
    expect(toastSpy).not.toHaveBeenCalled();

    // 3. No exact subagent match, but thread has subagents + right panel -> opens Agents tab fallback.
    cleanup?.();
    onOpenAgentsPanel.mockClear();
    const hostFallbackPanel = await renderAsync(
      createElement(
        HostProvider,
        { value: { client: makeFakeHost({}), now: () => new Date(), desktop: false, build: null } } as Parameters<typeof HostProvider>[0],
        createElement(
          TimelineConversationLinkContext.Provider,
          {
            value: {
              subagents: [{ key: "native:other", origin: "provider_native", subagentId: UUID_OTHER, title: "Other" }],
              onOpenThread,
              onOpenAgentsPanel,
            },
          },
          createElement(ChatMarkdown, {
            text: `[대화 보기](conversation://${UUID_LOWER})`,
            cwd: undefined,
            environmentId: ENV_ID,
          }),
        ),
      ),
    );
    act(() => hostFallbackPanel.querySelector<HTMLButtonElement>("[data-markdown-conversation-link]")!.click());
    expect(onOpenAgentsPanel).toHaveBeenCalledWith();
    expect(toastSpy).not.toHaveBeenCalled();

    // 4. Unlinked context (no subagents, no matching card) -> shows calm honest info toast.
    cleanup?.();
    onOpenAgentsPanel.mockClear();
    const hostUnlinked = await renderAsync(
      createElement(
        HostProvider,
        { value: { client: makeFakeHost({}), now: () => new Date(), desktop: false, build: null } } as Parameters<typeof HostProvider>[0],
        createElement(
          TimelineConversationLinkContext.Provider,
          { value: { subagents: [], onOpenThread, onOpenAgentsPanel } },
          createElement(ChatMarkdown, {
            text: `[대화 보기](conversation://${UUID_LOWER})`,
            cwd: undefined,
            environmentId: ENV_ID,
          }),
        ),
      ),
    );
    act(() => hostUnlinked.querySelector<HTMLButtonElement>("[data-markdown-conversation-link]")!.click());
    expect(onOpenThread).not.toHaveBeenCalled();
    expect(onOpenAgentsPanel).not.toHaveBeenCalled();
    expect(toastSpy).toHaveBeenCalledWith({
      type: "info",
      title: CONVERSATION_UNLINKED_TOAST_TITLE,
    });
  });

  it("V1BotMarkdown renders conversation://<uuid> chips interactively and navigates when a matching card exists", async () => {
    const navigated: Array<{ to?: string }> = [];
    setGoat2Navigator((options) => {
      navigated.push({ ...(options.to ? { to: options.to } : {}) });
    });
    const client = makeFakeHost({ [UUID_LOWER]: makeCard(UUID_LOWER, "Bot Worker") });

    const host = await renderAsync(
      createElement(
        HostProvider,
        { value: { client, now: () => new Date(), desktop: false, build: null } } as Parameters<typeof HostProvider>[0],
        createElement(V1BotMarkdown, {
          text: `Completed ([b0575585](conversation://${UUID_UPPER}))`,
        }),
      ),
    );
    const btn = host.querySelector<HTMLButtonElement>(`[data-markdown-conversation-link="${UUID_LOWER}"]`);
    expect(btn).not.toBeNull();
    expect(btn?.textContent).toBe("b0575585");
    act(() => btn!.click());
    expect(navigated).toEqual([{ to: `/goat2-local/${UUID_LOWER}` }]);
  });

  it("strips invalid raw HTML conversation:// links (including leading whitespace) and formats uppercase autolinks cleanly", async () => {
    const client = makeFakeHost({
      [UUID_LOWER]: makeCard(UUID_LOWER, "Resolved Subagent Title"),
    });
    const markdown = [
      'Raw invalid: <a href="conversation://not-a-uuid">bad1</a> and <a href=" conversation://not-a-uuid">bad2</a>.',
      "",
      `Uppercase autolink: <CONVERSATION://${UUID_UPPER}> and uncarded <CONVERSATION://${UUID_OTHER.toUpperCase()}>.`,
    ].join("\n");

    const host = await renderAsync(
      createElement(
        HostProvider,
        { value: { client, now: () => new Date(), desktop: false, build: null } } as Parameters<typeof HostProvider>[0],
        createElement(ChatMarkdown, {
          text: markdown,
          cwd: undefined,
          environmentId: ENV_ID,
        }),
      ),
    );

    const anchors = [...host.querySelectorAll<HTMLAnchorElement>("a")];
    for (const a of anchors) {
      const href = a.getAttribute("href") ?? "";
      expect(href.toLowerCase()).not.toContain("conversation:");
    }

    const convButtons = [...host.querySelectorAll<HTMLButtonElement>("[data-markdown-conversation-link]")];
    expect(convButtons).toHaveLength(2);
    // Carded uppercase autolink displays the resolved thread title instead of the raw uppercase URI.
    expect(convButtons[0]?.getAttribute("data-markdown-conversation-link")).toBe(UUID_LOWER);
    expect(convButtons[0]?.textContent).toBe("Resolved Subagent Title");
    // Uncarded uppercase autolink displays the short UUID instead of the raw uppercase URI.
    expect(convButtons[1]?.getAttribute("data-markdown-conversation-link")).toBe(UUID_OTHER);
    expect(convButtons[1]?.textContent).toBe(UUID_OTHER.slice(0, 8));
  });
});
