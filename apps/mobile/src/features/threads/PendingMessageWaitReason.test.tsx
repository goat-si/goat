// @vitest-environment jsdom
import { MessageId } from "@goat/contracts";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

const harness = vi.hoisted(() => ({
  uncertain: true,
  checking: false,
  reason: undefined as string | undefined,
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
vi.mock("../../state/threadOutboxWaitReasons", () => ({
  useQueuedMessageWaitReason: () => harness.reason,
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
  it("renders the inline muted pill for uncertain delivery and wires Check, Resend, and Discard", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    harness.uncertain = true;
    harness.checking = false;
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
});
