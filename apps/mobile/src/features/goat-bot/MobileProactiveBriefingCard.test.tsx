import { sha256HexUtf8 } from "@goat2/client";
import { MAIN_BOT_ID, type EnvironmentId } from "@goat2/contracts";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const openExternalUrlMock = vi.hoisted(() => vi.fn(async () => true));
const socketMock = vi.hoisted(() => ({
  sent: [] as Array<Record<string, unknown>>,
  nextReply: vi.fn((_frame: Record<string, unknown>) => ({ ok: true, value: { proactive: {} } })),
}));

vi.mock("../../lib/uuid", () => {
  let id = 0;
  return { uuidv4: () => `req-${++id}` };
});
vi.mock("../../lib/openExternalUrl", () => ({
  tryOpenExternalUrl: openExternalUrlMock,
}));
vi.mock("react-native", () => ({
  View: ({ children, testID }: { children?: ReactNode; testID?: string }) => (
    <div data-testid={testID}>{children}</div>
  ),
  ScrollView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Text: ({ children, accessibilityRole }: { children?: ReactNode; accessibilityRole?: string }) => (
    <span role={accessibilityRole}>{children}</span>
  ),
  Pressable: ({
    children,
    onPress,
    disabled,
    accessibilityLabel,
    accessibilityState,
  }: {
    children?: ReactNode;
    onPress?: () => void;
    disabled?: boolean;
    accessibilityLabel?: string;
    accessibilityState?: { expanded?: boolean };
  }) => (
    <button
      type="button"
      aria-label={accessibilityLabel}
      aria-expanded={accessibilityState?.expanded}
      disabled={disabled}
      onClick={onPress}
    >
      {children}
    </button>
  ),
  TextInput: ({
    value,
    onChangeText,
    accessibilityLabel,
    editable,
  }: {
    value?: string;
    onChangeText?: (text: string) => void;
    accessibilityLabel?: string;
    editable?: boolean;
  }) => (
    <textarea
      aria-label={accessibilityLabel}
      value={value ?? ""}
      readOnly={editable === false}
      onChange={(e) => onChangeText?.(e.currentTarget.value)}
    />
  ),
  Modal: ({ visible, children }: { visible?: boolean; children?: ReactNode }) =>
    visible ? <div role="dialog">{children}</div> : null,
}));

import { MobileProactiveBriefingCard } from "./MobileProactiveBriefingCard";
import {
  attachMobileProactiveSocket,
  resetProactiveClientForTests,
  type ProactiveBriefing,
  type ProactiveDraft,
} from "./proactiveClient";

const ENV_ID = "env-card-test" as EnvironmentId;

const SAMPLE_BRIEFING: ProactiveBriefing = {
  id: "brf_1",
  botId: MAIN_BOT_ID,
  kind: "morning_briefing",
  triggerKind: "schedule",
  firingId: "morning:goat:2026-12-12",
  createdAtMs: 1_765_000_000_000,
  title: "Morning check-in: 2 updates",
  summary: "1 PR check failed and 1 Slack mention awaits reply.",
  status: "unread",
  tokenCostEst: 0,
  provenance: {
    triggerKind: "schedule",
    firingId: "morning:goat:2026-12-12",
    evaluatedAtMs: 1_765_000_000_000,
    timezone: "Asia/Seoul",
    sourcesScanned: ["github", "slack"],
    incompleteSources: ["slack:C999"],
    tokenCostEst: 0,
    lateCatchUp: false,
  },
  items: [
    {
      causeKey: "pr_status:org/repo#42:sha1",
      sourceKind: "github",
      urgency: "nudge",
      title: "CI failed on PR #42",
      summary: "Unit tests failed on macos-15.",
      sourceLabel: "org/repo #42",
      muteSourceId: "org/repo",
      updatedAtMs: 1_765_000_000_000,
      threadId: "thr_42",
      externalUrl: "https://github.com/org/repo/pull/42",
      whySurfaced: "CI check state changed on head commit abc123.",
    },
    {
      causeKey: "slack_mention:C123:1700.1",
      sourceKind: "slack",
      urgency: "digest",
      title: "Release question in #eng-releases",
      summary: "Alice asked if the patch is ready.",
      sourceLabel: "#eng-releases",
      muteSourceId: "slack:C123",
      updatedAtMs: 1_765_000_000_000,
      draftId: "drf_1",
      whySurfaced: "Opted-in channel message flagged as awaiting reply.",
    },
  ],
};

const SAMPLE_DRAFT: ProactiveDraft = {
  id: "drf_1",
  briefingId: "brf_1",
  platform: "slack",
  connectionId: "conn_1",
  channelId: "C123",
  channelName: "eng-releases",
  threadTs: "1700.1",
  authorLabel: "Alice",
  sourceExcerpt: "Is the mobile build green for today?",
  draftText: "Yes, running the final verification pass now.",
  status: "pending",
  createdAtMs: 1_765_000_000_000,
};

function setupSocket() {
  const listeners = new Map<string, Set<(event: { type: string; data?: string }) => void>>();
  const socket = {
    readyState: 1,
    addEventListener(type: string, cb: (event: { type: string; data?: string }) => void) {
      let set = listeners.get(type);
      if (!set) {
        set = new Set();
        listeners.set(type, set);
      }
      set.add(cb);
    },
    removeEventListener(type: string, cb: (event: { type: string; data?: string }) => void) {
      listeners.get(type)?.delete(cb);
    },
    send(raw: string) {
      const parsed = JSON.parse(raw) as Record<string, unknown>;
      socketMock.sent.push(parsed);
      const reply = socketMock.nextReply(parsed);
      const payload = JSON.stringify({
        type: "command_result",
        reqId: parsed.reqId,
        ...reply,
      });
      queueMicrotask(() => {
        for (const cb of listeners.get("message") ?? []) {
          cb({ type: "message", data: payload });
        }
      });
    },
    close() {},
    emit(frame: unknown) {
      const payload = JSON.stringify(frame);
      for (const cb of listeners.get("message") ?? []) {
        cb({ type: "message", data: payload });
      }
    },
  };
  attachMobileProactiveSocket(socket as never, ENV_ID, "node-1");
  socket.emit({ type: "phone_hello", environmentId: ENV_ID });
  return socket;
}

describe("MobileProactiveBriefingCard", () => {
  let container: HTMLDivElement;
  let root: ReturnType<typeof createRoot>;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    socketMock.sent.length = 0;
    socketMock.nextReply.mockImplementation((frame) => {
      const action = (frame.action as { action?: string } | undefined)?.action;
      if (action === "list_briefings") {
        return {
          ok: true,
          value: {
            proactive: {
              briefings: [SAMPLE_BRIEFING],
              drafts: [SAMPLE_DRAFT],
            },
          },
        };
      }
      if (action === "prepare_draft_send") {
        return {
          ok: true,
          value: {
            proactive: {
              draftChallenge: {
                draftId: "drf_1",
                approvalNonce: "nonce-123",
                expiresAtMs: 9_999_999_999_999,
                channelId: "C123",
                threadTs: "1700.1",
              },
            },
          },
        };
      }
      return { ok: true, value: { proactive: {} } };
    });
    openExternalUrlMock.mockClear();
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
    resetProactiveClientForTests();
  });

  it("renders nothing when no unread briefing exists", async () => {
    await act(async () => {
      root.render(
        <MobileProactiveBriefingCard environmentId={ENV_ID} onSelectThread={vi.fn()} />,
      );
    });
    expect(container.querySelector('[data-testid="mobile-proactive-briefing-card"]')).toBeNull();
  });

  it("renders unread briefing, provenance, thread/PR opens, snooze, mute, dismiss, and confirmed draft send", async () => {
    const socket = setupSocket();
    socket.emit({
      type: "proactive_changed",
      subId: "sub-cards",
      status: {
        enabled: true,
        paused: false,
        unreadBriefings: 1,
        pendingDrafts: 1,
        dailyTokensUsed: 0,
        dailyTokenBudget: 50_000,
        discordTokenConfigured: false,
        latestBriefing: SAMPLE_BRIEFING,
      },
    });
    const onSelectThread = vi.fn();

    await act(async () => {
      root.render(
        <MobileProactiveBriefingCard environmentId={ENV_ID} onSelectThread={onSelectThread} />,
      );
    });

    expect(container.textContent).toContain("Morning briefing");
    expect(container.textContent).toContain("Morning check-in: 2 updates");
    expect(container.textContent).toContain("CI failed on PR #42");

    // Expand provenance drawer ("Why this fired")
    const whyButtons = [...container.querySelectorAll("button")].filter((btn) =>
      btn.textContent?.includes("Why this fired"),
    );
    await act(async () => {
      whyButtons[0]?.click();
    });
    expect(container.textContent).toContain("CI check state changed on head commit abc123.");
    expect(container.textContent).toContain("Incomplete: slack:C999");

    // Open thread & Open PR
    const openThreadBtn = [...container.querySelectorAll("button")].find((btn) =>
      btn.textContent?.includes("Open thread"),
    );
    await act(async () => {
      openThreadBtn?.click();
    });
    expect(onSelectThread).toHaveBeenCalledWith({ environmentId: ENV_ID, id: "thr_42" });

    const openPrBtn = [...container.querySelectorAll("button")].find((btn) =>
      btn.textContent?.includes("Open PR"),
    );
    await act(async () => {
      openPrBtn?.click();
    });
    expect(openExternalUrlMock).toHaveBeenCalledWith(
      "https://github.com/org/repo/pull/42",
      "external-link",
    );

    // Snooze 1 hour
    const snoozeBtn = [...container.querySelectorAll("button")].find((btn) =>
      btn.textContent?.includes("Snooze"),
    );
    await act(async () => {
      snoozeBtn?.click();
    });
    const oneHourBtn = [...container.querySelectorAll("button")].find((btn) =>
      btn.textContent?.includes("1 hour"),
    );
    await act(async () => {
      oneHourBtn?.click();
    });
    expect(
      socketMock.sent.some(
        (frame) =>
          (frame.action as { action?: string } | undefined)?.action === "snooze_item",
      ),
    ).toBe(true);

    // Draft reply modal flow -> prepare_draft_send -> edit -> send_draft with SHA-256
    const draftBtn = [...container.querySelectorAll("button")].find((btn) =>
      btn.textContent?.includes("Draft reply"),
    );
    await act(async () => {
      draftBtn?.click();
    });
    const dialog = container.querySelector('[role="dialog"]');
    expect(dialog).not.toBeNull();
    expect(dialog?.textContent).toContain(
      "Never sent automatically. Review and edit before sending.",
    );

    const textarea = dialog?.querySelector("textarea");
    expect(textarea?.value).toBe("Yes, running the final verification pass now.");

    const sendBtn = [...(dialog?.querySelectorAll("button") ?? [])].find((btn) =>
      btn.textContent?.includes("Send reply"),
    );
    await act(async () => {
      sendBtn?.click();
    });
    const sendFrame = socketMock.sent.find(
      (frame) => (frame.action as { action?: string } | undefined)?.action === "send_draft",
    );
    expect(sendFrame?.action).toMatchObject({
      action: "send_draft",
      draftId: "drf_1",
      approvalNonce: "nonce-123",
      expectedChannelId: "C123",
      expectedThreadTs: "1700.1",
      text: "Yes, running the final verification pass now.",
      approvedTextSha256: sha256HexUtf8("Yes, running the final verification pass now."),
    });
    expect(container.querySelector('[role="dialog"]')).toBeNull();

    // Mute & Dismiss
    const muteBtn = [...container.querySelectorAll("button")].find((btn) =>
      btn.textContent?.includes("Mute"),
    );
    await act(async () => {
      muteBtn?.click();
    });
    expect(
      socketMock.sent.some(
        (frame) =>
          (frame.action as { action?: string; muted?: boolean } | undefined)?.action ===
            "mute_source" &&
          (frame.action as { muted?: boolean }).muted === true,
      ),
    ).toBe(true);

    const dismissBtn = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Dismiss briefing"]',
    );
    await act(async () => {
      dismissBtn?.click();
    });
    expect(
      socketMock.sent.some(
        (frame) =>
          (frame.action as { action?: string } | undefined)?.action === "dismiss_briefing",
      ),
    ).toBe(true);
  });

  it("matches GOAT 2 host main botId ('goat') when rendered under mobile MAIN_BOT_ID ('main')", async () => {
    const socket = setupSocket();
    socket.emit({
      type: "proactive_changed",
      subId: "sub-cards",
      status: {
        enabled: true,
        paused: false,
        unreadBriefings: 1,
        pendingDrafts: 0,
        dailyTokensUsed: 0,
        dailyTokenBudget: 50_000,
        discordTokenConfigured: false,
        latestBriefing: { ...SAMPLE_BRIEFING, botId: "goat" },
      },
    });

    await act(async () => {
      root.render(
        <MobileProactiveBriefingCard
          environmentId={ENV_ID}
          botId={MAIN_BOT_ID}
          onSelectThread={vi.fn()}
        />,
      );
    });

    expect(container.textContent).toContain("Morning check-in: 2 updates");
  });
});
