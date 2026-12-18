// @vitest-environment jsdom
import { EnvironmentId, MessageId, ThreadId } from "@goat2/contracts";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", async () => {
  const { createElement } = await import("react");
  const box = (tag: string) => (props: Record<string, unknown> & { children?: ReactNode }) =>
    createElement(
      tag,
      {
        "data-testid": props.testID,
        "data-class": props.className,
        "data-style": props.style ? JSON.stringify(props.style) : undefined,
        "aria-label": props.accessibilityLabel,
        role: props.accessibilityRole,
        onClick: typeof props.onPress === "function" ? (props.onPress as () => void) : undefined,
      },
      props.children,
    );
  return {
    View: box("div"),
    Text: box("span"),
    Pressable: box("button"),
    Image: box("img"),
    Platform: { OS: "ios" },
    StyleSheet: { create: (value: unknown) => value },
  };
});
vi.mock("react-native-reanimated", async () => {
  const { createElement } = await import("react");
  return {
    default: {
      View: (props: Record<string, unknown> & { children?: ReactNode }) =>
        createElement(
          "div",
          { "data-testid": props.testID, "data-class": props.className },
          props.children,
        ),
    },
    FadeIn: { duration: () => ({}) },
    FadeInUp: { duration: () => ({}) },
  };
});
vi.mock("expo-haptics", () => ({ selectionAsync: async () => {} }));
vi.mock("../../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode; className?: string }) => (
    <span data-class={props.className}>{props.children}</span>
  ),
}));
vi.mock("../../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <i data-symbol={props.name} />,
}));
vi.mock("../../../i18n/safeGT", () => ({ useSafeGT: () => (text: string) => text }));
vi.mock("../CollapsibleUserMessageBody", () => ({
  CollapsibleUserMessageBody: (props: { children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("./UserMessageContent", () => ({
  UserMessageContent: (props: { text: string }) => <div data-testid="user-message-content">{props.text}</div>,
}));
vi.mock("../RemoteReportCard", () => ({
  RemoteReportCard: (props: { report: { body: string } }) => (
    <div data-testid="remote-report-card">{props.report.body}</div>
  ),
}));
vi.mock("../AgentMessageFold", () => ({
  AgentMessageSentByLabel: () => <span>Sent from another thread</span>,
  AgentMessageFoldHeader: (props: { summary: string }) => <span>{props.summary}</span>,
  OpenSenderThreadButton: () => <button>Open thread</button>,
}));
vi.mock("../CopyTextButton", () => ({
  CopyTextButton: (props: { text: string; accessibilityLabel?: string }) => (
    <button aria-label={props.accessibilityLabel ?? "Copy"}>{props.text.slice(0, 8)}</button>
  ),
}));
vi.mock("../UserMessageCopyButton", () => ({
  UserMessageCopyButton: () => <button aria-label="Copy message">Copy</button>,
}));
vi.mock("../ThreadMarkdownImage", () => ({
  MarkdownImageAvailableWidthContext: ({ children }: { children?: ReactNode }) => <>{children}</>,
}));
vi.mock("../standing-instructions-row", () => ({ StandingInstructionsRow: () => null }));
vi.mock("../guestMessageStyle", () => ({ GuestBubbleTint: () => null, GuestMessageName: () => null }));
vi.mock("../LiveAssistantMarkdownContent", () => ({ LiveAssistantMarkdownContent: () => null }));
vi.mock("../thread-context-divider", () => ({ ThreadContextDivider: () => null }));
vi.mock("../TurnDiffStat", () => ({ TurnDiffStat: () => null }));
vi.mock("../TurnThreadCards", () => ({ TurnThreadCards: () => null }));
vi.mock("../turnArtifactCards", () => ({ TurnArtifactCards: () => null }));
vi.mock("../ThreadWorkflowOpening", () => ({ ThreadWorkflowOpening: () => null }));
vi.mock("../thread-workflow-opening", () => ({ ThreadWorkflowOpening: () => null }));
vi.mock("../AssistantReader", () => ({ ReadResponseButton: () => null }));
vi.mock("../AssistantForkButton", () => ({ AssistantForkButton: () => null }));
vi.mock("../PendingMessageWaitReason", () => ({ PendingMessageWaitReason: () => null }));
vi.mock("../MessageAttachmentImage", () => ({ MessageAttachmentImage: () => null }));
vi.mock("../MessageImageCollage", () => ({ MessageImageCollage: () => null }));
vi.mock("../MessageAttachmentUnknown", () => ({ MessageAttachmentUnknown: () => null }));
vi.mock("../UserMessageVideo", () => ({ UserMessageVideo: () => null }));
vi.mock("./MessageAttachments", () => ({ MessageAttachmentFile: () => null, MessageAttachmentList: () => null }));
vi.mock("./ThreadAutomationMessageRow", () => ({ ThreadAutomationMessageRow: () => <div data-testid="automation-row" /> }));
vi.mock("./PrWatchEventRow", () => ({ PrWatchEventRow: () => <div data-testid="pr-watch-row" /> }));
vi.mock("./BoardWakeEventRow", () => ({ BoardWakeEventRow: () => <div data-testid="board-wake-row" /> }));
vi.mock("../../../lib/sentImageHandoff", () => ({ rememberSentImage: () => {}, sentImageHandoff: () => undefined }));
vi.mock("../../../lib/composerContextClipboard", () => ({ writeComposerContextClipboard: async () => true }));
vi.mock("../../../lib/composerImageGallery", () => ({ composerImageGallery: () => [] }));
vi.mock("../../../lib/wideMarkdownBlocks", () => ({ hasWideMarkdownBlock: () => false }));
vi.mock("../../../components/ui/statusLabels", () => ({ localizeThreadStatus: (s: string) => s }));
vi.mock("../thread-work-log", () => ({ ThreadDisclosureChevron: () => <span data-testid="chevron" /> }));
vi.mock("../userMessageIntentBadge", () => ({ resolveUserMessageIntentBadge: () => null }));
vi.mock("../../../state/entities", () => ({ useQuietThreadShell: () => null }));
vi.mock("../../../state/threads", () => ({ useEnvironmentLive: () => false }));
vi.mock("../useOpenLinkedThread", () => ({ useOpenLinkedThread: () => () => {} }));

import { renderMessageEntry } from "./renderMessageEntry";
import { nativeThreadFeedBlocker, overlayLiveTexts } from "../threadFeedNativeRowMapper";
import type { ThreadFeedRow } from "../pending-thread-feed";
import type { FeedEntryRenderProps } from "./types";

const USER_BUBBLE_COLOR = "#2B2E35";
const envId = EnvironmentId.make("env-1");
const threadId = ThreadId.make("thr-1");

function makeProps(expandedWorkRows: Record<string, boolean> = {}): FeedEntryRenderProps {
  return {
    environmentId: envId,
    threadId,
    detailRef: null,
    offline: false,
    onUseArtifactTemplate: undefined,
    skills: undefined,
    dispatchingMessageId: null,
    onEditPendingMessage: null,
    workspaceRoot: null,
    setupFoldRowId: null,
    worktreeSetup: null,
    setupDetailsOpen: false,
    onOpenSetupDetails: () => {},
    formatMessageTime: () => "오후 7:20",
    copiedRowId: null,
    expandedWorkRows,
    workRowSizing: {} as FeedEntryRenderProps["workRowSizing"],
    workGroupScrollPositions: new Map(),
    terminalAssistantMessageIds: new Set(),
    unsettledTurnId: null,
    compactionLabelsByEntryId: new Map(),
    failedRunIds: new Set(),
    onCopyWorkRow: () => {},
    onToggleWorkGroup: () => {},
    onToggleWorkRow: () => {},
    onToggleTurnFold: () => {},
    onOpenTurnDiff: () => {},
    onPressPreview: () => {},
    onPlaybackStart: () => {},
    markdownLinkHandlers: { onLinkPress: () => {} } as unknown as FeedEntryRenderProps["markdownLinkHandlers"],
    renderMarkdownImage: () => null,
    renderViewedImage: () => null,
    renderReasoning: () => null,
    iconSubtleColor: "#888",
    replyActionSize: { button: 28, icon: 14 },
    screenColor: "#16171A",
    userBubbleColor: USER_BUBBLE_COLOR,
    markdownStyles: { user: {}, assistant: {} } as unknown as FeedEntryRenderProps["markdownStyles"],
    reviewCommentColors: {} as FeedEntryRenderProps["reviewCommentColors"],
    reviewCommentBubbleWidth: 300,
    themeAppearance: "dark",
    duoColumns: false,
    userBubbleMaxWidth: 300,
    markdownContentWidth: 340,
    contentWidth: 360,
    threadTitle: "Test thread",
    workflowOpening: null,
  };
}

function makeEntry(overrides: {
  id?: string;
  text: string;
  createdBy?: "user" | "agent" | "system";
  creationSource?: "web" | "mobile" | "mcp" | "server" | "provider";
  senderThreadId?: ThreadId;
}): Extract<ThreadFeedRow, { type: "message" }> {
  const id = MessageId.make(overrides.id ?? "msg-1");
  return {
    type: "message",
    id: `entry:${id}`,
    createdAt: "2026-12-18T10:20:00Z",
    message: {
      id,
      role: "user",
      text: overrides.text,
      createdAt: "2026-12-18T10:20:00Z",
      updatedAt: "2026-12-18T10:20:00Z",
      streaming: false,
      ...(overrides.createdBy ? { createdBy: overrides.createdBy } : {}),
      ...(overrides.creationSource ? { creationSource: overrides.creationSource } : {}),
      ...(overrides.senderThreadId ? { senderThreadId: overrides.senderThreadId } : {}),
    } as Extract<ThreadFeedRow, { type: "message" }>["message"],
  };
}

let cleanup: (() => Promise<void>) | null = null;
afterEach(async () => {
  await cleanup?.();
  cleanup = null;
});

async function renderEntry(entry: Extract<ThreadFeedRow, { type: "message" }>, expanded: Record<string, boolean> = {}) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => {
    root.render(<>{renderMessageEntry(entry, makeProps(expanded))}</>);
  });
  cleanup = () => act(async () => root.unmount());
  return container;
}

describe("normal thread internal/cross-thread/watchdog/remote_reports rendering", () => {
  it("never renders [GOAT watchdog: SILENT_DEATH] as a right-aligned user bubble", async () => {
    const entry = makeEntry({
      id: "watchdog-1",
      createdBy: "system",
      creationSource: "web",
      text: '[GOAT watchdog: SILENT_DEATH] Your worker for "lane-a" (thr_abc) stopped at 2026-12-18T10:18:08Z without reporting a result.',
    });
    const container = await renderEntry(entry);
    expect(container.innerHTML).not.toContain("items-end");
    expect(container.innerHTML).not.toContain(USER_BUBBLE_COLOR);
    expect(container.textContent).not.toContain("Read ·");
    expect(container.querySelector('[data-testid="internal-system-message-watchdog"]')).not.toBeNull();
    expect(nativeThreadFeedBlocker([entry])).not.toBeNull();
  });

  it("never renders [GOAT runtime note: ...] as a right-aligned user bubble even without createdBy", async () => {
    const entry = makeEntry({
      id: "runtime-1",
      text: "[GOAT runtime note: GOAT cleanly stopped and resumed this idle Antigravity process to save memory.]",
    });
    const container = await renderEntry(entry);
    expect(container.innerHTML).not.toContain("items-end");
    expect(container.innerHTML).not.toContain(USER_BUBBLE_COLOR);
    expect(container.querySelector('[data-testid="internal-system-message-runtime_note"]')).not.toBeNull();
    expect(nativeThreadFeedBlocker([entry])).not.toBeNull();
  });

  it("never renders cross-thread agent messages as right-aligned user bubbles", async () => {
    const entry = makeEntry({
      id: "agent-1",
      createdBy: "agent",
      creationSource: "mcp",
      senderThreadId: ThreadId.make("thr_parent"),
      text: '[GOAT: the agent in GOAT thread "thr_parent" sent this message, not the user.]\n\nPlease verify mobile.',
    });
    const container = await renderEntry(entry);
    expect(container.innerHTML).not.toContain("items-end");
    expect(container.innerHTML).not.toContain(USER_BUBBLE_COLOR);
    expect(container.querySelector('[data-testid="internal-system-message-cross_thread"]')).not.toBeNull();
    expect(nativeThreadFeedBlocker([entry])).not.toBeNull();
  });

  it("routes <remote_reports> with createdBy: system to RemoteReportCard, never a right-aligned user bubble", async () => {
    const entry = makeEntry({
      id: "reports-1",
      createdBy: "system",
      text: "<remote_reports>\nThread lane-1 (completed): All green.\n</remote_reports>",
    });
    const container = await renderEntry(entry);
    expect(container.innerHTML).not.toContain("items-end");
    expect(container.innerHTML).not.toContain(USER_BUBBLE_COLOR);
    expect(container.querySelector('[data-testid="remote-report-card"]')).not.toBeNull();
    expect(nativeThreadFeedBlocker([entry])).not.toBeNull();
  });

  it("still renders normal user messages as right-aligned user bubbles", async () => {
    const entry = makeEntry({
      id: "human-1",
      createdBy: "user",
      creationSource: "mobile",
      text: "Check the latest PR status please",
    });
    const container = await renderEntry(entry);
    expect(container.innerHTML).toContain("items-end");
    expect(container.innerHTML).toContain(USER_BUBBLE_COLOR);
    expect(container.querySelector('[data-testid^="internal-system-message-"]')).toBeNull();
    expect(nativeThreadFeedBlocker([entry])).toBeNull();
  });

  it("expands internal rows cleanly without raw envelope brackets, side stripes, or user bubble styling", async () => {
    const entry = makeEntry({
      id: "watchdog-expanded",
      createdBy: "system",
      creationSource: "web",
      text: '[GOAT watchdog: SILENT_DEATH] Your worker for "lane-a" (thr_abc) stopped without reporting.',
    });
    const container = await renderEntry(entry, { "internal:watchdog-expanded": true });
    expect(container.innerHTML).not.toContain("items-end");
    expect(container.innerHTML).not.toContain(USER_BUBBLE_COLOR);
    expect(container.innerHTML).not.toMatch(/border-[ls]-/);
    expect(container.querySelector('[data-testid="user-message-content"]')?.textContent).toBe(
      'Your worker for "lane-a" (thr_abc) stopped without reporting.',
    );
    expect(container.querySelector('[aria-label="Copy message"]')).not.toBeNull();
  });

  it("suppresses leaked NO_REPLY + <USER_REQUEST> + <ADDITIONAL_METADATA> assistant bubbles in normal threads too", async () => {
    const leaked = [
      "NO_REPLY",
      "user",
      "<USER_REQUEST>",
      '[GOAT watchdog: SILENT_DEATH] Your worker stopped.',
      "</USER_REQUEST>",
      "<ADDITIONAL_METADATA>",
      "The current local time is: 2026-12-18T19:38:44+09:00.",
      "</ADDITIONAL_METADATA>",
    ].join("\n");
    const entry: Extract<ThreadFeedRow, { type: "message" }> = {
      type: "message",
      id: "entry:assistant-leak",
      createdAt: "2026-12-18T10:38:44Z",
      message: {
        id: MessageId.make("assistant-leak"),
        role: "assistant",
        text: leaked,
        createdAt: "2026-12-18T10:38:44Z",
        updatedAt: "2026-12-18T10:38:44Z",
        streaming: false,
      } as Extract<ThreadFeedRow, { type: "message" }>["message"],
    };
    const container = await renderEntry(entry);
    expect(container.innerHTML).toBe("");
    expect(nativeThreadFeedBlocker([entry])).toBe("suppressed-assistant-protocol");
  });

  it("sanitizes leaked <USER_REQUEST> protocol blocks appended during native streaming overlay", () => {
    const baseRow = {
      id: "entry:assistant-stream",
      kind: "assistant" as const,
      streaming: true,
      text: { base: 0, value: "Done." },
    };
    const live = new Map([
      [
        "entry:assistant-stream",
        "Done.\n\nuser\n<USER_REQUEST>\n[GOAT watchdog: SILENT_DEATH] worker stopped\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\ntime\n</ADDITIONAL_METADATA>",
      ],
    ]);
    const updated = overlayLiveTexts([baseRow], live);
    expect((updated[0] as { text?: { value: string } })?.text?.value).toBe("Done.");

    const suppressed = overlayLiveTexts(
      [baseRow],
      new Map([["entry:assistant-stream", "NO_REPLY\nuser\n<USER_REQUEST>\nwatchdog\n</USER_REQUEST>"]]),
    );
    expect((suppressed[0] as { text?: { value: string } })?.text?.value).toBe("");
  });

  it("keeps streaming assistant rows mounted when the initial chunk matches a NO_REPLY prefix (e.g. '응', 'No', '**')", async () => {
    for (const firstChunk of ["응", "No", "**", "("]) {
      const entry: Extract<ThreadFeedRow, { type: "message" }> = {
        type: "message",
        id: `entry:stream-${firstChunk}`,
        createdAt: "2026-12-18T10:38:44Z",
        message: {
          id: MessageId.make(`stream-${firstChunk}`),
          role: "assistant",
          text: firstChunk,
          createdAt: "2026-12-18T10:38:44Z",
          updatedAt: "2026-12-18T10:38:44Z",
          streaming: true,
        } as Extract<ThreadFeedRow, { type: "message" }>["message"],
      };
      const container = await renderEntry(entry);
      expect(container.innerHTML).not.toBe("");
      expect(nativeThreadFeedBlocker([entry])).toBeNull();
    }
  });
});
