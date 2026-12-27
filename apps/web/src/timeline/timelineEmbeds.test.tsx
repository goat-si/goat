// @vitest-environment jsdom
import { createElement, act } from "react";
import { createRoot } from "react-dom/client";
import * as DateTime from "effect/DateTime";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  EnvironmentId,
  MessageId,
  NodeId,
  ProviderDriverKind,
  ProviderInstanceId,
  RunId,
  ThreadId,
  TurnItemId,
  type AssistantCitation,
  type OrchestrationV2ModelSwitch,
  type OrchestrationV2TurnItem,
  type ResponseContextRecord,
} from "@goat2/contracts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import type { CodexArtifactTemplate } from "@goat2/client/codex-artifact-templates";
import type { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { emptyState } from "../host/store.ts";
import { V2EventTimelineRow } from "../components/chat/TimelineV2EventRow.tsx";
import {
  TimelineRowCtx,
  type TimelineRowSharedState,
} from "../components/chat/timelineRowContext.ts";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore.ts";
import type { ChatFileAttachment } from "../types.ts";
import { clearAssetUrlCache } from "../assets/assetUrls.ts";
import {
  AssistantCitationChip,
  AssistantCitationEmbed,
  ResponseReplyCard,
} from "../components/chat/AssistantCitationChip.tsx";
import { CodexArtifactTemplateCard } from "../components/chat/CodexArtifactTemplateCard.tsx";
import { UserVideoAttachment } from "../components/chat/UserVideoAttachment.tsx";
import {
  EnvironmentSubagentAvatar,
  isV2LifecycleItem,
  ModelSwitchRow,
  SubagentElapsed,
  SubagentNotificationLink,
  V2LifecycleRow,
} from "../components/chat/V2LifecycleRow.tsx";
import { InlineAudioPreview } from "../components/files/InlineAudioPreview.tsx";
import { setGoat2Navigator } from "../npm-shims/tanstack-react-router.tsx";
import { rightPanelThreadRef } from "../rightPanel/rightPanelControls.ts";
import { sanitizeMediaUrl } from "./assetUrl.ts";
import { TimelineConversationLinkContext, TimelineThreadContext, TimelineWorkspaceContext } from "./threadContext.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const ENV_ID = EnvironmentId.make("goat2-local");
const THREAD_ID = ThreadId.make("t-main");
const CHILD_THREAD_ID = ThreadId.make("t-child");
const RUN_ID = RunId.make("run-1");
const NOW_ISO = "2026-11-30T12:00:00.000Z";
const NOW_UTC = DateTime.makeUnsafe(NOW_ISO);

let cleanup: (() => void) | null = null;
let clipboardWriteText: ReturnType<typeof vi.fn>;

beforeEach(() => {
  clipboardWriteText = vi.fn(async () => undefined);
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText: clipboardWriteText },
  });
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  clearAssetUrlCache();
  setGoat2Navigator(() => {});
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

function render(node: ReturnType<typeof createElement>) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

async function flushMicrotasks() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

function baseTurnItem(id = "item-1", status: OrchestrationV2TurnItem["status"] = "completed") {
  return {
    id: TurnItemId.make(id),
    threadId: THREAD_ID,
    runId: RUN_ID,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: 1,
    status,
    title: null,
    startedAt: NOW_UTC,
    completedAt: status === "completed" ? NOW_UTC : null,
    updatedAt: NOW_UTC,
  };
}

describe("Wave 6-W5: V2LifecycleRow & lifecycle helpers", () => {
  it("classifies lifecycle items accurately with isV2LifecycleItem", () => {
    const lifecycleTypes = [
      "run_interrupt_request",
      "run_interrupt_result",
      "compaction",
      "handoff",
      "fork",
      "subagent",
      "thread_created",
    ] as const;
    for (const type of lifecycleTypes) {
      expect(isV2LifecycleItem({ ...baseTurnItem(), type } as unknown as OrchestrationV2TurnItem)).toBe(true);
    }
    for (const type of ["assistant_message", "system_notice", "error", "command_execution"] as const) {
      expect(isV2LifecycleItem({ ...baseTurnItem(), type } as unknown as OrchestrationV2TurnItem)).toBe(false);
    }
  });

  it("renders compaction lifecycle rows across completed, running, failed, and stopped states", () => {
    const onOpenThread = vi.fn();
    const cases = [
      {
        status: "completed" as const,
        beforeTokenCount: 182_000,
        afterTokenCount: 41_000,
        expectedLabel: "Context compacted",
        expectedDetail: "182000 → 41000 tokens",
      },
      {
        status: "running" as const,
        expectedLabel: "Compacting context",
      },
      {
        status: "failed" as const,
        summary: "Context limit exceeded",
        expectedLabel: "Context compaction failed",
        expectedDetail: "Context limit exceeded",
      },
      {
        status: "cancelled" as const,
        expectedLabel: "Context compaction stopped",
      },
    ];

    for (const entry of cases) {
      cleanup?.();
      const item = {
        ...baseTurnItem("comp-1", entry.status),
        type: "compaction",
        driver: ProviderDriverKind.make("codex"),
        ...(entry.summary ? { summary: entry.summary } : {}),
        ...(entry.beforeTokenCount !== undefined ? { beforeTokenCount: entry.beforeTokenCount } : {}),
        ...(entry.afterTokenCount !== undefined ? { afterTokenCount: entry.afterTokenCount } : {}),
      } as unknown as OrchestrationV2TurnItem;

      const host = render(
        createElement(V2LifecycleRow, {
          item,
          environmentId: ENV_ID,
          createdAt: NOW_ISO,
          timestampFormat: "24-hour",
          runs: [],
          onOpenThread,
        }),
      );
      expect(host.querySelector('[data-v2-item-type="compaction"]')).not.toBeNull();
      expect(host.textContent).toContain(entry.expectedLabel);
      if (entry.expectedDetail) {
        expect(host.textContent).toContain(entry.expectedDetail);
      }
    }
  });

  it("renders interrupt request/result, fork, thread_created, handoff, and subagent lifecycle rows", () => {
    const onOpenThread = vi.fn();

    // 1. run_interrupt_request
    let host = render(
      createElement(V2LifecycleRow, {
        item: {
          ...baseTurnItem("int-req"),
          type: "run_interrupt_request",
          message: "User pressed stop",
        } as unknown as OrchestrationV2TurnItem,
        environmentId: ENV_ID,
        createdAt: NOW_ISO,
        timestampFormat: "24-hour",
        runs: [],
        onOpenThread,
      }),
    );
    expect(host.querySelector('[data-v2-item-type="run_interrupt_request"]')).not.toBeNull();
    expect(host.textContent).toContain("Interrupt requested");
    expect(host.textContent).toContain("User pressed stop");

    // 2. run_interrupt_result
    cleanup?.();
    host = render(
      createElement(V2LifecycleRow, {
        item: {
          ...baseTurnItem("int-res"),
          type: "run_interrupt_result",
          message: "Stopped cleanly",
        } as unknown as OrchestrationV2TurnItem,
        environmentId: ENV_ID,
        createdAt: NOW_ISO,
        timestampFormat: "24-hour",
        runs: [],
        onOpenThread,
      }),
    );
    expect(host.querySelector('[data-v2-item-type="run_interrupt_result"]')).not.toBeNull();
    expect(host.textContent).toContain("Run interrupted");
    expect(host.textContent).toContain("Stopped cleanly");

    // 3. fork
    cleanup?.();
    host = render(
      createElement(V2LifecycleRow, {
        item: {
          ...baseTurnItem("fork-1"),
          type: "fork",
          source: { type: "thread", threadId: THREAD_ID },
          targetThreadId: CHILD_THREAD_ID,
        } as unknown as OrchestrationV2TurnItem,
        environmentId: ENV_ID,
        createdAt: NOW_ISO,
        timestampFormat: "24-hour",
        runs: [],
        onOpenThread,
      }),
    );
    const forkButton = host.querySelector<HTMLButtonElement>("button");
    expect(forkButton).not.toBeNull();
    expect(host.textContent).toContain("Conversation fork");
    act(() => forkButton!.click());
    expect(onOpenThread).toHaveBeenCalledWith(CHILD_THREAD_ID);

    // 4. thread_created
    cleanup?.();
    onOpenThread.mockClear();
    host = render(
      createElement(V2LifecycleRow, {
        item: {
          ...baseTurnItem("tc-1"),
          type: "thread_created",
          title: "Investigate flaky test",
          targetThreadId: CHILD_THREAD_ID,
          targetRunId: null,
          targetProviderInstanceId: ProviderInstanceId.make("codex"),
          targetModel: "gpt-5",
        } as unknown as OrchestrationV2TurnItem,
        environmentId: ENV_ID,
        createdAt: NOW_ISO,
        timestampFormat: "24-hour",
        runs: [],
        onOpenThread,
      }),
    );
    expect(host.textContent).toContain("Created thread · Investigate flaky test");
    const openChat = host.querySelector<HTMLButtonElement>("button");
    expect(openChat?.textContent).toContain("Open chat");
    act(() => openChat!.click());
    expect(onOpenThread).toHaveBeenCalledWith(CHILD_THREAD_ID);

    // 5. handoff
    cleanup?.();
    host = render(
      createElement(V2LifecycleRow, {
        item: {
          ...baseTurnItem("ho-1"),
          type: "handoff",
          title: "handed off 2 turns",
          fromProviderInstanceIds: [ProviderInstanceId.make("codex")],
          toProviderInstanceId: ProviderInstanceId.make("claude"),
          toModel: "claude-sonnet-4",
        } as unknown as OrchestrationV2TurnItem,
        environmentId: ENV_ID,
        createdAt: NOW_ISO,
        timestampFormat: "24-hour",
        runs: [],
        onOpenThread,
      }),
    );
    // G16 owner wording: "Switched to <provider> · handed off N turns" (no provider list here: the instance id stands in).
    expect(host.querySelector('[data-v2-item-type="handoff"]')).not.toBeNull();
    expect(host.textContent).toContain("Switched to claude");
    expect(host.textContent).toContain("handed off 2 turns");
    for (const [status, label] of [["running", "Switching to claude"], ["failed", "Couldn’t switch to claude"]] as const) {
      cleanup?.();
      host = render(
        createElement(V2LifecycleRow, {
          item: {
            ...baseTurnItem("ho-2", status),
            type: "handoff",
            fromProviderInstanceIds: [ProviderInstanceId.make("codex")],
            toProviderInstanceId: ProviderInstanceId.make("claude"),
          } as unknown as OrchestrationV2TurnItem,
          environmentId: ENV_ID,
          createdAt: NOW_ISO,
          timestampFormat: "24-hour",
          runs: [],
          onOpenThread,
        }),
      );
      expect(host.textContent).toContain(label);
      expect(host.textContent).not.toContain("handed off");
    }

    // 6. subagent (interactive when childThreadId is set)
    cleanup?.();
    onOpenThread.mockClear();
    host = render(
      createElement(V2LifecycleRow, {
        item: {
          ...baseTurnItem("sa-1"),
          type: "subagent",
          subagentId: NodeId.make("sa-node-1"),
          providerInstanceId: ProviderInstanceId.make("codex"),
          origin: "delegated",
          driver: ProviderDriverKind.make("codex"),
          title: "Subagent: Code Reviewer",
          prompt: "Review PR",
          progress: "Inspecting diff",
          result: "Found 2 issues",
          childThreadId: CHILD_THREAD_ID,
          startedAt: DateTime.makeUnsafe("2026-11-30T12:00:00.000Z"),
          completedAt: DateTime.makeUnsafe("2026-11-30T12:00:12.000Z"),
        } as unknown as OrchestrationV2TurnItem,
        environmentId: ENV_ID,
        createdAt: NOW_ISO,
        timestampFormat: "24-hour",
        runs: [],
        onOpenThread,
      }),
    );
    const subagentBtn = host.querySelector<HTMLButtonElement>('[data-v2-item-type="subagent"]');
    expect(subagentBtn).not.toBeNull();
    expect(subagentBtn?.textContent).toContain("Code Reviewer");
    expect(subagentBtn?.textContent).toContain("Found 2 issues");
    expect(subagentBtn?.textContent).toContain("12s");
    act(() => subagentBtn!.click());
    expect(onOpenThread).toHaveBeenCalledWith(CHILD_THREAD_ID);
  });

  it("renders EnvironmentSubagentAvatar, SubagentElapsed, ModelSwitchRow, and SubagentNotificationLink fallback", () => {
    const avatarHost = render(
      createElement(EnvironmentSubagentAvatar, {
        environmentId: ENV_ID,
        providerInstanceId: ProviderInstanceId.make("codex"),
        driver: ProviderDriverKind.make("codex"),
        status: "running",
      }),
    );
    expect(avatarHost.querySelector("[data-subagent-avatar]")).not.toBeNull();
    expect(avatarHost.querySelector('[data-subagent-status-dot="running"]')).not.toBeNull();

    cleanup?.();
    const elapsedHost = render(
      createElement(SubagentElapsed, {
        agent: {
          status: "completed",
          startedAt: "2026-11-30T12:00:00.000Z",
          completedAt: "2026-11-30T12:01:05.000Z",
        },
      }),
    );
    expect(elapsedHost.textContent).toBe("1m 5s");

    cleanup?.();
    const modelSwitch: OrchestrationV2ModelSwitch = {
      from: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5" },
      to: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5.4" },
    };
    const switchHost = render(
      createElement(ModelSwitchRow, {
        environmentId: ENV_ID,
        modelSwitch,
      }),
    );
    expect(switchHost.querySelector('[data-v2-item-type="model_switch"]')).not.toBeNull();
    expect(switchHost.textContent).toContain("gpt-5 → gpt-5.4");

    cleanup?.();
    const unchangedHost = render(
      createElement(ModelSwitchRow, {
        environmentId: ENV_ID,
        modelSwitch: {
          from: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5" },
          to: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5" },
        },
      }),
    );
    expect(unchangedHost.textContent).toBe("");

    cleanup?.();
    const fallbackHost = render(
      createElement(SubagentNotificationLink, {
        parentRef: scopeThreadRef(ENV_ID, THREAD_ID),
        childThreadId: CHILD_THREAD_ID,
        outcome: "completed",
        createdAt: NOW_ISO,
        timestampFormat: "24-hour",
        onOpenThread: vi.fn(),
        fallback: createElement("span", { "data-fallback": "yes" }, "Plain fallback"),
      }),
    );
    expect(fallbackHost.querySelector('[data-fallback="yes"]')?.textContent).toBe("Plain fallback");

    // Provider-native subagent (childThreadId === null) renders a clickable button that opens
    // the right-panel Agents tab focused directly on that native subagent's canonical key.
    cleanup?.();
    useRightPanelStore.setState({ byThreadKey: {}, threadPanelVisibilityByThreadKey: {} });
    const nativeItem = {
      ...baseTurnItem("sa-native", "running"),
      type: "subagent",
      subagentId: NodeId.make("sa-node-2"),
      providerInstanceId: ProviderInstanceId.make("codex"),
      origin: "provider_native",
      driver: ProviderDriverKind.make("codex"),
      title: "Search index",
      prompt: "Search",
      progress: "Scanning files",
      result: null,
      childThreadId: null,
      startedAt: NOW_UTC,
      completedAt: null,
    } as unknown as OrchestrationV2TurnItem;
    const nativeSubagentHost = render(
      createElement(V2LifecycleRow, {
        item: nativeItem,
        environmentId: ENV_ID,
        createdAt: NOW_ISO,
        timestampFormat: "24-hour",
        runs: [],
        onOpenThread: vi.fn(),
      }),
    );
    const nativeRow = nativeSubagentHost.querySelector<HTMLButtonElement>('[data-v2-item-type="subagent"]');
    expect(nativeRow?.tagName).toBe("BUTTON");
    expect(nativeRow?.getAttribute("aria-label")).toBe("Open Search index");
    expect(nativeRow?.textContent).toContain("Search index");
    expect(nativeRow?.textContent).toContain("Scanning files");
    expect(nativeRow?.textContent).toContain("Running");
    act(() => {
      nativeRow?.click();
    });
    const panelState = selectThreadRightPanelState(
      useRightPanelStore.getState().byThreadKey,
      rightPanelThreadRef(THREAD_ID),
    );
    expect(panelState.isOpen).toBe(true);
    expect(panelState.activeSurfaceId).toBe("agents");
    const agentsSurface = panelState.surfaces.find((surface) => surface.kind === "agents");
    expect(agentsSurface && agentsSurface.kind === "agents" ? agentsSurface.selectedAgentKey : null).toBe(
      `native:${THREAD_ID}:codex:sa-node-2`,
    );

    // Multi-agent group (Kicked off 2 agents): trigger expands inline list; clicking native member
    // invokes onOpenAgentsPanel with its exact key, while clicking app_owned member calls onOpenThread.
    cleanup?.();
    const onOpenAgentsPanel = vi.fn();
    const onOpenGroupThread = vi.fn();
    const appOwnedItem = {
      ...baseTurnItem("sa-app", "completed"),
      type: "subagent",
      subagentId: NodeId.make("sa-app-1"),
      providerInstanceId: ProviderInstanceId.make("codex"),
      origin: "app_owned",
      driver: ProviderDriverKind.make("codex"),
      title: "App worker",
      prompt: "Build",
      progress: undefined,
      result: "Done",
      childThreadId: ThreadId.make("t-child-worker"),
      startedAt: NOW_UTC,
      completedAt: NOW_UTC,
    } as unknown as OrchestrationV2TurnItem;
    const groupRow = {
      kind: "event" as const,
      id: "group-row-1",
      createdAt: NOW_ISO,
      continuesWorkLog: false,
      projectedItem: { item: nativeItem, visibility: "local" as const, sourceThreadId: THREAD_ID },
      subagents: [
        { item: nativeItem, visibility: "local" as const, sourceThreadId: THREAD_ID },
        { item: appOwnedItem, visibility: "local" as const, sourceThreadId: THREAD_ID },
      ],
    };
    const groupHost = render(
      createElement(
        TimelineConversationLinkContext.Provider,
        { value: { subagents: [], onOpenThread: onOpenGroupThread, onOpenAgentsPanel } },
        createElement(
          TimelineRowCtx.Provider,
          {
            value: {
              activeThreadEnvironmentId: ENV_ID,
              timestampFormat: "24-hour",
              runs: [],
              onOpenThread: onOpenGroupThread,
              onToggleWorkEntry: vi.fn(),
              workGroupViewState: { expandedEntries: new Set<string>() },
            } as never,
          },
          createElement(V2EventTimelineRow, { row: groupRow as never }),
        ),
      ),
    );
    const groupTrigger = groupHost.querySelector<HTMLButtonElement>('[aria-label="Kicked off 2 agents"]');
    expect(groupTrigger).not.toBeNull();
    expect(groupHost.querySelectorAll('button[data-v2-item-type="subagent"]')).toHaveLength(0);
    act(() => {
      groupTrigger?.click();
    });
    const expandedButtons = groupHost.querySelectorAll<HTMLButtonElement>('button[data-v2-item-type="subagent"]');
    expect(expandedButtons).toHaveLength(2);
    act(() => {
      expandedButtons[0]?.click();
    });
    expect(onOpenAgentsPanel).toHaveBeenCalledWith(`native:${THREAD_ID}:codex:sa-node-2`);
    expect(onOpenGroupThread).not.toHaveBeenCalled();
    act(() => {
      expandedButtons[1]?.click();
    });
    expect(onOpenGroupThread).toHaveBeenCalledWith(ThreadId.make("t-child-worker"));

    // SubagentElapsed returns empty when startedAt is null
    cleanup?.();
    const noStartHost = render(
      createElement(SubagentElapsed, {
        agent: { status: "running", startedAt: null, completedAt: null },
      }),
    );
    expect(noStartHost.textContent).toBe("");
  });
});

describe("Wave 6-W5: AssistantCitationEmbed / AssistantCitationChip / ResponseReplyCard", () => {
  const citation: AssistantCitation = {
    version: 1,
    environmentId: ENV_ID,
    threadId: THREAD_ID,
    messageId: MessageId.make("msg-42"),
    text: "Use exponential backoff with jitter",
    prefix: "Always ",
    suffix: " on retries.",
    start: 7,
    end: 42,
    comment: "Apply this to the webhook worker.",
  };

  it("renders highlighted excerpt, comment, copy action, and navigates when source is unmounted", async () => {
    const navigated: Array<{ to?: string }> = [];
    setGoat2Navigator((options) => {
      navigated.push({ ...(options.to ? { to: options.to } : {}) });
    });

    const host = render(
      createElement(AssistantCitationEmbed, { citation, leading: false, trailing: false }),
    );
    const embed = host.querySelector('[data-assistant-citation-embed="true"]');
    expect(embed).not.toBeNull();
    expect(host.querySelector("mark")?.textContent).toBe("Use exponential backoff with jitter");
    expect(host.textContent).toContain("…Always");
    expect(host.textContent).toContain("on retries.…");
    expect(host.textContent).toContain("Apply this to the webhook worker.");

    // Click source jump -> navigates to thread when source element is not mounted
    const sourceBtn = host.querySelector<HTMLButtonElement>("button:not([data-citation-copy-button])");
    expect(sourceBtn).not.toBeNull();
    act(() => sourceBtn!.click());
    expect(navigated).toEqual([{ to: "/goat2-local/t-main" }]);

    // Click copy button -> copies quoted text
    const copyBtn = host.querySelector<HTMLButtonElement>('[data-citation-copy-button="true"]');
    expect(copyBtn).not.toBeNull();
    act(() => copyBtn!.click());
    await flushMicrotasks();
    expect(clipboardWriteText).toHaveBeenCalledWith("Use exponential backoff with jitter");
  });

  it("scrolls mounted citation source element into view instead of navigating away", () => {
    const navigated: Array<{ to?: string }> = [];
    setGoat2Navigator((options) => {
      navigated.push({ ...(options.to ? { to: options.to } : {}) });
    });

    const sourceEl = document.createElement("div");
    sourceEl.dataset.assistantCitationSource = "msg-42";
    sourceEl.dataset.assistantCitationThread = "t-main";
    sourceEl.dataset.assistantCitationEnvironment = "goat2-local";
    const scrollIntoView = vi.fn();
    sourceEl.scrollIntoView = scrollIntoView;
    document.body.appendChild(sourceEl);

    const host = render(createElement(AssistantCitationChip, { citation }));
    const chip = host.querySelector('[data-assistant-citation-chip="true"]');
    expect(chip).not.toBeNull();
    const jumpBtn = host.querySelector<HTMLButtonElement>("button:not([data-citation-copy-button])");
    act(() => jumpBtn!.click());
    expect(scrollIntoView).toHaveBeenCalledTimes(1);
    expect(scrollIntoView).toHaveBeenLastCalledWith({ behavior: "smooth", block: "center" });
    expect(navigated).toEqual([]);

    // With the app's own Reduce motion switch the page jumps there.
    document.documentElement.setAttribute("data-reduced-motion", "true");
    try {
      act(() => jumpBtn!.click());
      expect(scrollIntoView).toHaveBeenLastCalledWith({ behavior: "auto", block: "center" });
    } finally { document.documentElement.removeAttribute("data-reduced-motion"); }
  });

  it("renders ResponseReplyCard with subagent titles and excerpt", () => {
    const record: ResponseContextRecord = {
      kind: "response",
      label: "Backoff advice",
      citation,
      itemId: TurnItemId.make("item-9"),
      subagents: [{ id: NodeId.make("sa-1"), title: "Worker A" } as unknown as NonNullable<ResponseContextRecord["subagents"]>[number]],
    } as unknown as ResponseContextRecord;
    const host = render(
      createElement(ResponseReplyCard, {
        record,
        copyMarkdown: "[Reply]",
        leading: true,
        trailing: true,
      }),
    );
    expect(host.textContent).toContain("Worker A");
    expect(host.textContent).toContain("Use exponential backoff with jitter");
  });
});

describe("Wave 6-W5: CodexArtifactTemplateCard", () => {
  const template: CodexArtifactTemplate = {
    artifactKind: "presentation",
    displayName: "Quarterly Architecture Review",
    skillDirectory: "/skills/artifact-template-arch-review",
    skillName: "artifact-template-arch-review",
  };

  it("renders metadata, prompt preview, copy action, and Use template callback", async () => {
    const onUse = vi.fn();
    const host = render(createElement(CodexArtifactTemplateCard, { template, onUse }));
    const group = host.querySelector('[data-chat-markdown-artifact-template]');
    expect(group?.getAttribute("role")).toBe("group");
    expect(group?.getAttribute("data-artifact-kind")).toBe("presentation");
    expect(group?.getAttribute("data-skill-name")).toBe("artifact-template-arch-review");
    expect(host.textContent).toContain("Quarterly Architecture Review");
    expect(host.textContent).toContain("Presentation template");
    expect(host.querySelector("[data-artifact-template-prompt]")?.textContent).toContain(
      "$artifact-template-arch-review",
    );

    const copyBtn = host.querySelector<HTMLButtonElement>("[data-artifact-template-copy]");
    expect(copyBtn).not.toBeNull();
    act(() => copyBtn!.click());
    await flushMicrotasks();
    expect(clipboardWriteText).toHaveBeenCalledWith(
      "Create a presentation using the $artifact-template-arch-review template about…",
    );

    const useBtn = [...host.querySelectorAll<HTMLButtonElement>("button")].find((btn) =>
      btn.textContent?.includes("Use template"),
    );
    expect(useBtn).toBeDefined();
    act(() => useBtn!.click());
    expect(onUse).toHaveBeenCalledWith(template);
  });

  it("omits Use template button when onUse is not provided", () => {
    const host = render(createElement(CodexArtifactTemplateCard, { template }));
    const useBtn = [...host.querySelectorAll<HTMLButtonElement>("button")].find((btn) =>
      btn.textContent?.includes("Use template"),
    );
    expect(useBtn).toBeUndefined();
  });
});

describe("Wave 6-W5: InlineAudioPreview & audio URL safety", () => {
  it("validates audio URL schemes strictly via sanitizeMediaUrl", () => {
    expect(sanitizeMediaUrl("https://cdn.example.com/clip.mp3", "audio")).toBe(
      "https://cdn.example.com/clip.mp3",
    );
    expect(sanitizeMediaUrl("http://127.0.0.1:4242/api/assets/clip.wav", "audio")).toBe(
      "http://127.0.0.1:4242/api/assets/clip.wav",
    );
    expect(sanitizeMediaUrl("/api/assets/audio-1", "audio")).toBe("/api/assets/audio-1");
    expect(sanitizeMediaUrl("blob:https://example.com/audio-id", "audio")).toBe(
      "blob:https://example.com/audio-id",
    );
    expect(sanitizeMediaUrl("data:audio/mpeg;base64,SUQz", "audio")).toBe(
      "data:audio/mpeg;base64,SUQz",
    );
    expect(sanitizeMediaUrl("data:audio/wav;base64,UklGR", "audio")).toBe(
      "data:audio/wav;base64,UklGR",
    );

    expect(sanitizeMediaUrl("javascript:alert(1)", "audio")).toBeNull();
    expect(sanitizeMediaUrl("vbscript:msgbox(1)", "audio")).toBeNull();
    expect(sanitizeMediaUrl("file:///etc/passwd", "audio")).toBeNull();
    expect(sanitizeMediaUrl("data:text/html,<script>alert(1)</script>", "audio")).toBeNull();
    expect(sanitizeMediaUrl("data:image/svg+xml,<svg onload=alert(1)>", "audio")).toBeNull();
    expect(sanitizeMediaUrl("data:video/mp4;base64,AAAA", "audio")).toBeNull();
    expect(sanitizeMediaUrl("//evil.com/clip.mp3", "audio")).toBeNull();
  });

  it("renders sandboxed HTML5 <audio controls preload='metadata'> for safe URLs and triggers onOpen", () => {
    const onOpen = vi.fn();
    const host = render(
      createElement(InlineAudioPreview, {
        name: "voice-note.mp3",
        src: "data:audio/mpeg;base64,SUQz",
        copyMarkdown: "![voice](voice-note.mp3)",
        onOpen,
      }),
    );
    const root = host.querySelector('[data-inline-audio-preview]');
    expect(root?.getAttribute("data-audio-state")).toBe("ready");
    expect(root?.getAttribute("data-markdown-copy")).toBe("![voice](voice-note.mp3)");
    const audio = host.querySelector<HTMLAudioElement>("audio");
    expect(audio).not.toBeNull();
    expect(audio?.controls).toBe(true);
    expect(audio?.getAttribute("preload")).toBe("metadata");
    expect(audio?.getAttribute("src")).toBe("data:audio/mpeg;base64,SUQz");

    const openBtn = [...host.querySelectorAll<HTMLButtonElement>("button")].find((b) =>
      b.textContent?.includes("Open"),
    );
    expect(openBtn).toBeDefined();
    act(() => openBtn!.click());
    expect(onOpen).toHaveBeenCalledTimes(1);
  });

  it("blocks unsafe audio URL schemes and shows unavailable fallback with no <audio> tag", () => {
    for (const unsafeSrc of [
      "javascript:alert(1)",
      "file:///tmp/secret.mp3",
      "data:text/html,<script>alert(1)</script>",
      "//evil.example/audio.mp3",
    ]) {
      cleanup?.();
      const host = render(
        createElement(InlineAudioPreview, {
          name: "bad.mp3",
          src: unsafeSrc,
        }),
      );
      expect(host.querySelector("audio"), unsafeSrc).toBeNull();
      expect(host.querySelector('[data-audio-state="unavailable"]'), unsafeSrc).not.toBeNull();
      expect(host.textContent).toContain("Audio unavailable");
    }
  });

  it("mints host workspace audio URLs through HostProvider", async () => {
    const command = vi.fn(async (body: Record<string, unknown>) => {
      if (body.type === "workspace_asset_url") {
        return {
          ok: true,
          value: { assetUrl: { relativeUrl: "/api/assets/audio-ws-1", expiresAt: Date.now() + 120_000 } },
        };
      }
      return { ok: false };
    });
    const snapshot = { state: emptyState(), connection: "open" as const, fromCache: false, outbox: [], demo: null };
    const fakeClient = {
      command,
      workspaceAssetUrl: (cwd: string, relativePath: string) => command({ type: "workspace_asset_url", cwd, relativePath }),
      getSnapshot: () => snapshot,
      subscribe: () => () => {},
      setDocumentHidden: () => {},
    } as unknown as HostClient;

    const host = render(
      createElement(
        HostProvider,
        { value: { client: fakeClient, now: () => new Date(), desktop: false, build: null } } as Parameters<typeof HostProvider>[0],
        createElement(
          TimelineThreadContext.Provider,
          { value: "t-main" },
          createElement(
            TimelineWorkspaceContext.Provider,
            { value: "/repo" },
            createElement(InlineAudioPreview, {
              name: "clip.wav",
              environmentId: ENV_ID,
              resource: {
                _tag: "media-file",
                threadId: THREAD_ID,
                path: "audio/clip.wav",
              },
            }),
          ),
        ),
      ),
    );
    await flushMicrotasks();
    const audio = host.querySelector<HTMLAudioElement>("audio");
    expect(audio).not.toBeNull();
    expect(audio?.getAttribute("src")).toContain("/api/assets/audio-ws-1");

    // Media load error transitions to unavailable fallback and Retry restores <audio>
    act(() => {
      audio!.dispatchEvent(new Event("error"));
    });
    expect(host.querySelector('[data-audio-state="unavailable"]')).not.toBeNull();
    const retryBtn = [...host.querySelectorAll<HTMLButtonElement>("button")].find((b) =>
      b.textContent?.includes("Retry"),
    );
    expect(retryBtn).toBeDefined();
    act(() => retryBtn!.click());
    await flushMicrotasks();
    expect(host.querySelector<HTMLAudioElement>("audio")).not.toBeNull();
  });
});

describe("Wave 6-W5: UserVideoAttachment", () => {
  const makeVideoFile = (overrides: Partial<ChatFileAttachment> = {}): ChatFileAttachment => ({
    type: "file",
    id: "vid-1",
    name: "demo.mp4",
    mimeType: "video/mp4",
    sizeBytes: 1024,
    previewUrl: "blob:https://example.com/demo-video",
    ...overrides,
  });

  it("renders sandboxed <video controls playsInline preload='metadata'> for safe URLs", () => {
    const onImageExpand = vi.fn();
    const ctx = {
      activeThreadEnvironmentId: ENV_ID,
      onImageExpand,
    } as unknown as TimelineRowSharedState;

    const host = render(
      createElement(
        TimelineRowCtx.Provider,
        { value: ctx },
        createElement(UserVideoAttachment, { file: makeVideoFile() }),
      ),
    );
    const root = host.querySelector('[data-user-video-attachment="vid-1"]');
    expect(root?.getAttribute("data-video-state")).toBe("ready");
    const video = host.querySelector<HTMLVideoElement>("video");
    expect(video).not.toBeNull();
    expect(video?.controls).toBe(true);
    expect(video?.playsInline).toBe(true);
    expect(video?.getAttribute("preload")).toBe("metadata");
    expect(video?.getAttribute("src")).toBe("blob:https://example.com/demo-video");

    const expandBtn = host.querySelector<HTMLButtonElement>("[data-video-expand-button]");
    expect(expandBtn).not.toBeNull();
    act(() => expandBtn!.click());
    expect(onImageExpand).toHaveBeenCalledTimes(1);
    expect(onImageExpand.mock.calls[0]?.[0]).toMatchObject({
      index: 0,
      images: [{ name: "demo.mp4", type: "video", src: "blob:https://example.com/demo-video" }],
    });
  });

  it("rejects unsafe video URL schemes and renders clean unavailable fallback with no <video> tag", () => {
    for (const unsafeUrl of [
      "javascript:alert(1)",
      "vbscript:evil",
      "file:///Users/test/demo.mp4",
      "data:text/html,<script>alert(1)</script>",
      "data:audio/mpeg;base64,SUQz",
      "//evil.example/demo.mp4",
    ]) {
      cleanup?.();
      const host = render(
        createElement(UserVideoAttachment, {
          file: makeVideoFile({ downloadable: false, previewUrl: unsafeUrl }),
        }),
      );
      expect(host.querySelector("video"), unsafeUrl).toBeNull();
      expect(host.querySelector('[data-video-state="unavailable"]'), unsafeUrl).not.toBeNull();
      expect(host.textContent).toContain("Video unavailable");
      expect(host.textContent).toContain("demo.mp4");
    }
  });

  it("mints attachment video URL through HostProvider when no previewUrl is present", async () => {
    const command = vi.fn(async (body: Record<string, unknown>) => {
      if (body.type === "create_asset_url") {
        return {
          ok: true,
          value: { assetUrl: { relativeUrl: "/api/assets/vid-att-1", expiresAt: Date.now() + 120_000 } },
        };
      }
      return { ok: false };
    });
    const snapshot = { state: emptyState(), connection: "open" as const, fromCache: false, outbox: [], demo: null };
    const fakeClient = {
      command,
      workspaceAssetUrl: (cwd: string, relativePath: string) => command({ type: "workspace_asset_url", cwd, relativePath }),
      getSnapshot: () => snapshot,
      subscribe: () => () => {},
      setDocumentHidden: () => {},
    } as unknown as HostClient;
    const ctx = {
      activeThreadEnvironmentId: ENV_ID,
      onImageExpand: vi.fn(),
    } as unknown as TimelineRowSharedState;

    const host = render(
      createElement(
        HostProvider,
        { value: { client: fakeClient, now: () => new Date(), desktop: false, build: null } } as Parameters<typeof HostProvider>[0],
        createElement(
          TimelineThreadContext.Provider,
          { value: "t-main" },
          createElement(
            TimelineRowCtx.Provider,
            { value: ctx },
            createElement(UserVideoAttachment, {
              file: makeVideoFile({ previewUrl: undefined } as unknown as Partial<ChatFileAttachment>),
            }),
          ),
        ),
      ),
    );
    await flushMicrotasks();
    const video = host.querySelector<HTMLVideoElement>("video");
    expect(video).not.toBeNull();
    expect(video?.getAttribute("src")).toContain("/api/assets/vid-att-1");

    // A video error triggers one automatic URL refresh. The host answers the same URL (a thread blob keeps its URL
    // while its claim lives, P14-2), so the player loads it again in a fresh element; a second error shows the
    // unavailable alert and manual Retry re-mints and recovers <video>.
    act(() => {
      video!.dispatchEvent(new Event("error"));
    });
    await flushMicrotasks();
    const reloaded = host.querySelector<HTMLVideoElement>("video");
    expect(reloaded).not.toBeNull();
    expect(reloaded).not.toBe(video);
    expect(reloaded?.getAttribute("src")).toContain("/api/assets/vid-att-1");
    expect(host.querySelector('[role="alert"]')).toBeNull();
    act(() => {
      reloaded!.dispatchEvent(new Event("error"));
    });
    await flushMicrotasks();
    const alert = host.querySelector('[role="alert"]');
    expect(alert).not.toBeNull();
    expect(alert?.textContent).toContain("Video unavailable");
    const retryBtn = [...host.querySelectorAll<HTMLButtonElement>("button")].find((b) =>
      b.textContent?.includes("Retry"),
    );
    expect(retryBtn).toBeDefined();
    act(() => retryBtn!.click());
    await flushMicrotasks();
    expect(host.querySelector<HTMLVideoElement>("video")).not.toBeNull();
  });
});
