// @vitest-environment jsdom
import { CommandId, EnvironmentId, MessageId, ThreadId } from "@goat/contracts";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";
import type { QueuedThreadMessage } from "../../state/thread-outbox-model";

const harness = vi.hoisted(() => ({
  uncertain: true,
  checking: false,
  reason: undefined as import("../../state/threadOutboxWaitReasons").QueuedMessageWaitReason | undefined,
  conflict: null as QueuedThreadMessage | null,
  onCheck: vi.fn(async (_id: MessageId) => "still-uncertain" as const),
  onResend: vi.fn((_id: MessageId) => {}),
  onDiscard: vi.fn(async (_id: MessageId) => true),
  onRetry: vi.fn((_id: MessageId) => {}),
}));

vi.mock("react-native", () => ({
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Pressable: ({
    children,
    onPress,
    disabled,
    accessibilityLabel,
    className,
  }: {
    children?: ReactNode;
    onPress?: () => void;
    disabled?: boolean;
    accessibilityLabel?: string;
    className?: string;
  }) => (
    <button
      aria-label={accessibilityLabel}
      disabled={disabled}
      className={className}
      onClick={onPress}
    >
      {children}
    </button>
  ),
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <svg data-symbol={props.name} />,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
}));
vi.mock("../../components/ui/Button", () => ({
  Button: (props: { label: string; onPress: () => void }) => (
    <button onClick={props.onPress}>{props.label}</button>
  ),
}));
vi.mock("../../state/threadOutboxConflicts", () => ({
  useQueuedMessageConflict: () => harness.conflict,
}));
vi.mock("./ThreadOutboxConflictBanner", () => ({
  ThreadOutboxConflictBanner: (props: { readonly message: QueuedThreadMessage }) => (
    <div data-testid="outbox-conflict-banner">{props.message.conflict?.reason ?? "conflict"}</div>
  ),
}));
vi.mock("../../state/threadOutboxWaitReasons", () => ({
  useQueuedMessageWaitReason: () => harness.reason,
}));
vi.mock("../../state/workspace", () => ({
  useWorkspaceEnvironments: () => [{ environmentId: "secondary", environmentLabel: "Studio" }],
}));
vi.mock("../../state/threadOutboxRetryRequests", () => ({
  UPLOAD_RETRY_EXHAUSTED_REASON: "Attachment upload failed. Retry to send this message.",
  retryQueuedMessage: (id: MessageId) => harness.onRetry(id),
}));
vi.mock("../../state/threadOutboxUncertain", () => ({
  useQueuedMessageDeliveryUncertain: () => harness.uncertain,
  useQueuedMessageDeliveryChecking: () => harness.checking,
  checkUncertainQueuedMessage: (id: MessageId) => harness.onCheck(id),
  resendUncertainQueuedMessage: (id: MessageId) => harness.onResend(id),
  discardUncertainQueuedMessage: (id: MessageId) => harness.onDiscard(id),
}));

import { PendingMessageWaitReason } from "./PendingMessageWaitReason";

const MSG_ID = MessageId.make("msg-pill-1");

describe("PendingMessageWaitReason", () => {
  it("explains a held mode refusal using the machine name", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    harness.uncertain = false;
    harness.conflict = null;
    harness.reason = { type: "plan-unavailable", environmentId: EnvironmentId.make("secondary") };
    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      await act(async () => root.render(<PendingMessageWaitReason messageId={MSG_ID} />));
      expect(container.textContent).toContain("Plan mode isn't available for this engine on Studio. Switch to Build, then send again.");
    } finally {
      harness.reason = undefined;
      await act(async () => root.unmount());
    }
  });
  it("renders the inline muted pill for uncertain delivery and wires Check, Resend, and Discard", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    harness.uncertain = true;
    harness.checking = false;
    harness.conflict = null;
    harness.onCheck.mockClear();
    harness.onResend.mockClear();
    harness.onDiscard.mockClear();

    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      await act(async () => root.render(<PendingMessageWaitReason messageId={MSG_ID} />));

      expect(container.textContent).toContain("Delivery uncertain");
      expect(container.textContent).toContain("Check");
      expect(container.textContent).toContain("Resend");
      expect(container.textContent).toContain("Discard");
      expect(container.querySelector('svg[data-symbol="questionmark.circle"]')).not.toBeNull();

      for (const label of ["Check", "Resend", "Discard"]) {
        const button = container.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`);
        expect(button).not.toBeNull();
        expect(button?.className).toContain("min-h-[44px]");
        expect(button?.className).toContain("min-w-[44px]");
      }

      await act(async () =>
        container.querySelector<HTMLButtonElement>('button[aria-label="Check"]')?.click(),
      );
      expect(harness.onCheck).toHaveBeenCalledWith(MSG_ID);

      await act(async () =>
        container.querySelector<HTMLButtonElement>('button[aria-label="Resend"]')?.click(),
      );
      expect(harness.onResend).toHaveBeenCalledWith(MSG_ID);

      await act(async () =>
        container.querySelector<HTMLButtonElement>('button[aria-label="Discard"]')?.click(),
      );
      expect(harness.onDiscard).toHaveBeenCalledWith(MSG_ID);
    } finally {
      await act(async () => root.unmount());
    }
  });

  it("renders the conflict banner with priority over the uncertain pill when a conflict exists", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    harness.uncertain = true;
    harness.checking = false;
    harness.conflict = {
      environmentId: EnvironmentId.make("env-1"),
      threadId: ThreadId.make("thr-1"),
      messageId: MSG_ID,
      commandId: CommandId.make("cmd-1"),
      text: "hello",
      attachments: [],
      createdAt: "2026-12-01T12:00:00.000Z",
      outboxState: "conflict",
      conflict: {
        reason: "Idempotency conflict on host.",
        detectedAt: "2026-12-01T12:00:05.000Z",
        code: "idempotency_conflict",
      },
    };

    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      await act(async () => root.render(<PendingMessageWaitReason messageId={MSG_ID} />));
      expect(container.querySelector('[data-testid="outbox-conflict-banner"]')?.textContent).toBe(
        "Idempotency conflict on host.",
      );
      expect(container.textContent).not.toContain("Delivery uncertain");
    } finally {
      harness.conflict = null;
      await act(async () => root.unmount());
    }
  });
});
