// @vitest-environment jsdom
import { CommandId, EnvironmentId, MessageId, ThreadId } from "@goat2/contracts";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  resolveOutboxMessageConflict: vi.fn(),
}));

vi.mock("react-native", () => ({
  View: (props: { children?: ReactNode; testID?: string }) => (
    <div data-testid={props.testID}>{props.children}</div>
  ),
  Pressable: (props: {
    children?: ReactNode;
    testID?: string;
    accessibilityLabel?: string;
    disabled?: boolean;
    onPress?: () => void;
  }) => (
    <button
      type="button"
      data-testid={props.testID}
      aria-label={props.accessibilityLabel}
      disabled={props.disabled}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <span data-symbol={props.name} />,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode }) => <span>{props.children}</span>,
}));
vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (source: string) => source,
}));
vi.mock("../../state/threadOutboxConflicts", () => ({
  resolveOutboxMessageConflict: (...args: unknown[]) =>
    mocks.resolveOutboxMessageConflict(...args),
}));

import {
  clearQueuedMessageConflict,
  decodeQueuedThreadMessage,
  encodeQueuedThreadMessage,
  isQueuedMessageInConflict,
  markQueuedMessageConflict,
  resolveQueuedMessageState,
  resolveThreadOutboxFailureAction,
  type QueuedThreadMessage,
} from "../../state/thread-outbox-model";
import { ThreadOutboxConflictBanner } from "./ThreadOutboxConflictBanner";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

function makeConflictedMessage(): QueuedThreadMessage {
  return markQueuedMessageConflict(
    {
      environmentId: EnvironmentId.make("env-1"),
      threadId: ThreadId.make("thr-1"),
      messageId: MessageId.make("msg-conflict-1"),
      commandId: CommandId.make("cmd-1"),
      text: "Check the deploy logs",
      attachments: [],
      createdAt: "2026-12-01T12:00:00.000Z",
    },
    {
      reason: "Connection closed before delivery was confirmed.",
      detectedAt: "2026-12-01T12:00:05.000Z",
      code: "unknown_outcome",
    },
  );
}

describe("outbox conflict model and ThreadOutboxConflictBanner", () => {
  beforeEach(() => {
    mocks.resolveOutboxMessageConflict.mockReset();
    mocks.resolveOutboxMessageConflict.mockResolvedValue(true);
  });

  it("round-trips conflict state through schema encoding and clears cleanly on resolution", () => {
    const conflicted = makeConflictedMessage();
    expect(isQueuedMessageInConflict(conflicted)).toBe(true);
    expect(resolveQueuedMessageState(conflicted)).toBe("conflict");

    const decoded = decodeQueuedThreadMessage(
      JSON.parse(JSON.stringify(encodeQueuedThreadMessage(conflicted))),
    );
    expect(decoded.outboxState).toBe("conflict");
    expect(decoded.conflict).toEqual({
      reason: "Connection closed before delivery was confirmed.",
      detectedAt: "2026-12-01T12:00:05.000Z",
      code: "unknown_outcome",
    });

    const cleared = clearQueuedMessageConflict(decoded, CommandId.make("cmd-2"));
    expect(isQueuedMessageInConflict(cleared)).toBe(false);
    expect(resolveQueuedMessageState(cleared)).toBe("queued");
    expect(cleared.commandId).toBe("cmd-2");
    expect(cleared.conflict).toBeUndefined();
  });

  it("classifies Goat2ResultUnknownError as uncertain and orchestration conflict errors as conflict", () => {
    expect(
      resolveThreadOutboxFailureAction({
        stage: "start-turn",
        error: { _tag: "Goat2ResultUnknownError", code: 1006, reason: "dropped" },
        interrupted: false,
      }),
    ).toBe("uncertain");
    expect(
      resolveThreadOutboxFailureAction({
        stage: "start-turn",
        error: { _tag: "OrchestrationV2DispatchCommandError", detail: "unknown_outcome" },
        interrupted: false,
      }),
    ).toBe("conflict");
    expect(
      resolveThreadOutboxFailureAction({
        stage: "start-turn",
        error: { _tag: "OrchestrationV2DispatchCommandError", detail: "idempotency_conflict" },
        interrupted: false,
      }),
    ).toBe("conflict");
    expect(
      resolveThreadOutboxFailureAction({
        stage: "start-turn",
        error: { _tag: "OrchestrationV2DispatchCommandError", detail: "sequence_conflict" },
        interrupted: false,
      }),
    ).toBe("conflict");
  });

  it("renders conflict banner and dispatches Send anyway and Discard actions", async () => {
    const message = makeConflictedMessage();
    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => {
      root.render(<ThreadOutboxConflictBanner message={message} />);
    });

    expect(host.querySelector('[data-testid="outbox-conflict-banner"]')).not.toBeNull();
    expect(host.textContent).toContain("Message conflict");
    expect(host.textContent).toContain("Connection closed before delivery was confirmed.");

    const retryBtn = host.querySelector(
      '[data-testid="outbox-conflict-retry"]',
    ) as HTMLButtonElement;
    await act(async () => {
      retryBtn.click();
    });
    expect(mocks.resolveOutboxMessageConflict).toHaveBeenCalledWith(message, "retry");

    const discardBtn = host.querySelector(
      '[data-testid="outbox-conflict-discard"]',
    ) as HTMLButtonElement;
    await act(async () => {
      discardBtn.click();
    });
    expect(mocks.resolveOutboxMessageConflict).toHaveBeenCalledWith(message, "discard");

    act(() => root.unmount());
  });
});
