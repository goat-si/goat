import type { BotWorkTask } from "@goat2/client-runtime/goatBot";
import { BotThreadRow, type OrchestrationV2ProjectedTurnItem } from "@goat2/contracts";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import { act, useImperativeHandle, type ReactNode, type Ref } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

const harness = vi.hoisted(() => ({
  detail: { status: "live", hasData: true, error: null as unknown },
  items: [] as ReadonlyArray<OrchestrationV2ProjectedTurnItem>,
  scrollToEnd: vi.fn(),
  scrollProps: null as null | {
    scrollEventThrottle?: number;
    onContentSizeChange?: (width: number, height: number) => void;
    onLayout?: (event: { nativeEvent: { layout: { height: number; width: number } } }) => void;
    onScroll?: (event: {
      nativeEvent: {
        contentOffset: { y: number };
        contentSize: { height: number };
        layoutMeasurement: { height: number };
      };
    }) => void;
    onScrollBeginDrag?: () => void;
    onScrollEndDrag?: (event: {
      nativeEvent: {
        contentOffset: { y: number };
        contentSize: { height: number };
        layoutMeasurement: { height: number };
      };
    }) => void;
  },
}));

vi.mock("react-native", () => ({
  View: ({ children, testID }: { children?: ReactNode; testID?: string }) => (
    <div data-testid={testID}>{children}</div>
  ),
  Text: ({ children, numberOfLines }: { children?: ReactNode; numberOfLines?: number }) => (
    <span data-lines={numberOfLines}>{children}</span>
  ),
  Pressable: (props: {
    children?: ReactNode;
    accessibilityLabel?: string;
    accessibilityState?: { expanded?: boolean };
    onPress?: () => void;
    testID?: string;
  }) => (
    <button
      data-testid={props.testID}
      aria-label={props.accessibilityLabel}
      aria-expanded={props.accessibilityState?.expanded}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
  ScrollView: (props: {
    ref?: Ref<{ scrollToEnd: (options?: { animated?: boolean }) => void }>;
    children?: ReactNode;
    testID?: string;
    scrollEventThrottle?: number;
    onContentSizeChange?: (width: number, height: number) => void;
    onLayout?: (event: { nativeEvent: { layout: { height: number; width: number } } }) => void;
    onScroll?: (event: {
      nativeEvent: {
        contentOffset: { y: number };
        contentSize: { height: number };
        layoutMeasurement: { height: number };
      };
    }) => void;
    onScrollBeginDrag?: () => void;
    onScrollEndDrag?: (event: {
      nativeEvent: {
        contentOffset: { y: number };
        contentSize: { height: number };
        layoutMeasurement: { height: number };
      };
    }) => void;
  }) => {
    harness.scrollProps = props;
    useImperativeHandle(props.ref, () => ({
      scrollToEnd: harness.scrollToEnd,
    }));
    return (
      <div data-testid={props.testID ?? "peek-scroll-view"} data-scrollview="true">
        {props.children}
      </div>
    );
  },
}));

vi.mock("react-native-svg", () => ({
  default: ({ children }: { children?: ReactNode }) => <svg>{children}</svg>,
  Path: ({ d }: { d?: string }) => <path d={d} />,
}));
vi.mock("uniwind", () => ({ withUniwind: <T,>(component: T) => component }));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: () => <span data-symbol="true" />,
}));
vi.mock("../../components/ui/Button", () => ({
  Button: (props: { label: string; onPress?: () => void }) => (
    <button onClick={props.onPress}>{props.label}</button>
  ),
}));
vi.mock("../settings/appearance/useScaledTextRole", () => ({
  useScaledTextRole: () => ({}),
}));
vi.mock("./GoatBotMarkdown", () => ({
  GoatBotMarkdown: ({ text }: { text: string }) => <p>{text}</p>,
}));
vi.mock("./MobileBotRemoteWork", () => ({
  MobileBotRemoteWork: () => null,
}));
vi.mock("../../state/use-thread-detail", () => ({
  useThreadDetail: () => ({
    status: harness.detail.status,
    data: harness.detail.hasData ? Option.some({}) : Option.none(),
    error: harness.detail.error === null ? Option.none() : Option.some(harness.detail.error),
  }),
  useThreadVisibleTurnItems: () => harness.items,
}));

import { MobileBotPeek } from "./MobileBotPeek";

const at = "2026-12-09T12:00:00.000Z";
const decode = Schema.decodeUnknownSync(BotThreadRow);
const taskRow = decode({
  kind: "task",
  task: { taskId: "task-1", title: "Audit mobile bot UX", status: "running", updatedAt: at },
  view: { taskId: "task-1", pinnedAt: null, doneAt: null, readThrough: null },
  lastActivityAt: at,
  unread: false,
  mainMessagesSinceQuiet: 0,
}) as Extract<BotThreadRow, { kind: "task" }>;

const entry: BotWorkTask = {
  row: taskRow,
  threads: [{ environmentId: "env-1", threadId: "worker-1" }] as unknown as BotWorkTask["threads"],
  subagents: [],
  remote: [],
  truncated: false,
};

function makeProjected(id: string, item: Record<string, unknown>, position = 0): OrchestrationV2ProjectedTurnItem {
  return {
    position,
    visibility: "local",
    sourceThreadId: "worker-1",
    sourceItemId: id,
    item: {
      id,
      threadId: "worker-1",
      runId: "run-1",
      ordinal: position,
      status: "completed",
      ...item,
    },
  } as unknown as OrchestrationV2ProjectedTurnItem;
}

const container = document.createElement("div");
let root: ReturnType<typeof createRoot> | undefined;

afterEach(async () => {
  if (root) await act(async () => root?.unmount());
  root = undefined;
  harness.detail = { status: "live", hasData: true, error: null };
  harness.items = [];
  harness.scrollProps = null;
  harness.scrollToEnd.mockReset();
});

async function renderPeek() {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  root ??= createRoot(container);
  await act(async () => {
    root?.render(
      <MobileBotPeek
        entry={entry}
        chips={new Map()}
        rows={[taskRow]}
        connected
        machineLabel="Studio Mac"
        onBack={() => {}}
        onOpenThread={() => {}}
        onOpenTask={() => {}}
      />,
    );
  });
}

describe("MobileBotPeek", () => {
  it("renders tool batches collapsed by default with humanized labels and expands on press", async () => {
    harness.items = [
      makeProjected(
        "cmd-1",
        {
          type: "command_execution",
          input: '/bin/zsh -lc "cd ~/.cache/goat2/scratch && git status -s"',
          startedAt: "2026-12-09T12:00:00.000Z",
          updatedAt: "2026-12-09T12:00:04.000Z",
        },
        0,
      ),
      makeProjected(
        "mcp-1",
        {
          type: "dynamic_tool",
          toolName: "goat-direct.goat_call",
          input: { path: "thread.read", args: { threadId: "thr_1" } },
          startedAt: "2026-12-09T12:00:04.000Z",
          updatedAt: "2026-12-09T12:00:06.000Z",
        },
        1,
      ),
      makeProjected(
        "msg-1",
        {
          type: "assistant_message",
          text: "Checked workspace state.",
        },
        2,
      ),
    ];

    await renderPeek();

    // Header back button stays pinned outside the activity ScrollView.
    const scrollView = container.querySelector('[data-scrollview="true"]');
    const backButton = container.querySelector('button[aria-label="Back to home. Audit mobile bot UX"]');
    expect(backButton).not.toBeNull();
    expect(scrollView?.contains(backButton)).toBe(false);

    // Fold starts collapsed: step count visible, zero step rows mounted yet.
    const foldButton = container.querySelector<HTMLButtonElement>('[data-testid="mobile-bot-peek-fold"]');
    expect(foldButton).not.toBeNull();
    expect(foldButton?.getAttribute("aria-expanded")).toBe("false");
    expect(foldButton?.textContent).toContain("2 steps");
    expect(container.querySelectorAll('[data-testid="mobile-bot-peek-step"]')).toHaveLength(0);

    // Expanding reveals humanized labels without raw wire IDs or shell wrappers.
    await act(async () => {
      foldButton?.click();
    });
    expect(foldButton?.getAttribute("aria-expanded")).toBe("true");
    const stepTexts = [...container.querySelectorAll('[data-testid="mobile-bot-peek-step"]')].map(
      (node) => node.textContent ?? "",
    );
    expect(stepTexts).toEqual(["Ran git status -s", "Read a GOAT thread"]);
    expect(container.textContent).not.toContain("/bin/zsh");
    expect(container.textContent).not.toContain("goat-direct");
  });

  it("anchors activity ScrollView to bottom on load and new activity, respects manual scroll-up, and avoids fold-toggle yank", async () => {
    harness.items = [
      makeProjected(
        "cmd-1",
        {
          type: "command_execution",
          input: "git status -s",
          startedAt: "2026-12-09T12:00:00.000Z",
          updatedAt: "2026-12-09T12:00:02.000Z",
        },
        0,
      ),
      makeProjected("msg-1", { type: "assistant_message", text: "First reply." }, 1),
    ];

    await renderPeek();
    expect(harness.scrollProps?.scrollEventThrottle).toBe(16);

    // Initial layout + content measurement anchors to bottom once.
    await act(async () => {
      harness.scrollProps?.onLayout?.({ nativeEvent: { layout: { width: 375, height: 300 } } });
      harness.scrollProps?.onContentSizeChange?.(375, 600);
    });
    expect(harness.scrollToEnd).toHaveBeenCalledWith({ animated: false });
    const countAfterInit = harness.scrollToEnd.mock.calls.length;

    // Toggling a fold open fires onContentSizeChange, but must NOT yank scroll to bottom.
    const foldButton = container.querySelector<HTMLButtonElement>('[data-testid="mobile-bot-peek-fold"]');
    await act(async () => {
      foldButton?.click();
    });
    await act(async () => {
      harness.scrollProps?.onContentSizeChange?.(375, 720);
    });
    expect(harness.scrollToEnd).toHaveBeenCalledTimes(countAfterInit);

    // User manually scrolls up away from the bottom.
    await act(async () => {
      harness.scrollProps?.onScrollBeginDrag?.();
      harness.scrollProps?.onScroll?.({
        nativeEvent: {
          contentOffset: { y: 80 },
          contentSize: { height: 720 },
          layoutMeasurement: { height: 300 },
        },
      });
    });

    // New activity arrives while scrolled up -> must NOT snap back to bottom.
    harness.items = [
      ...harness.items,
      makeProjected("msg-2", { type: "assistant_message", text: "Second reply." }, 2),
    ];
    await renderPeek();
    await act(async () => {
      harness.scrollProps?.onContentSizeChange?.(375, 820);
    });
    expect(harness.scrollToEnd).toHaveBeenCalledTimes(countAfterInit);

    // User scrolls back within 24px of bottom -> re-pins and anchors on next native measurement.
    await act(async () => {
      harness.scrollProps?.onScroll?.({
        nativeEvent: {
          contentOffset: { y: 505 },
          contentSize: { height: 820 },
          layoutMeasurement: { height: 300 },
        },
      });
    });
    harness.items = [
      ...harness.items,
      makeProjected("msg-3", { type: "assistant_message", text: "Third reply." }, 3),
    ];
    await renderPeek();
    // Must wait for native onContentSizeChange rather than flushing prematurely on stale height.
    expect(harness.scrollToEnd).toHaveBeenCalledTimes(countAfterInit);
    await act(async () => {
      harness.scrollProps?.onContentSizeChange?.(375, 920);
    });
    expect(harness.scrollToEnd).toHaveBeenCalledTimes(countAfterInit + 1);

    // Same-height signature update followed by fold toggle must NOT yank scroll.
    harness.items = [
      ...harness.items.slice(0, -1),
      makeProjected("msg-3", { type: "assistant_message", text: "Third reply!!" }, 3),
    ];
    await renderPeek();
    await act(async () => {
      foldButton?.click();
    });
    await act(async () => {
      harness.scrollProps?.onContentSizeChange?.(375, 800);
    });
    expect(harness.scrollToEnd).toHaveBeenCalledTimes(countAfterInit + 1);
  });

  it("anchors to bottom when thread finishes loading asynchronously (hasData false -> true)", async () => {
    harness.detail = { status: "synchronizing", hasData: false, error: null };
    harness.items = [];

    await renderPeek();
    await act(async () => {
      harness.scrollProps?.onLayout?.({ nativeEvent: { layout: { width: 375, height: 300 } } });
      harness.scrollProps?.onContentSizeChange?.(375, 24);
    });
    const afterLoadingCount = harness.scrollToEnd.mock.calls.length;

    // Thread finishes loading with real content; scrollToEnd must fire when new height is measured.
    harness.detail = { status: "live", hasData: true, error: null };
    harness.items = [
      makeProjected("msg-1", { type: "assistant_message", text: "Loaded transcript." }, 0),
    ];
    await renderPeek();
    expect(harness.scrollToEnd).toHaveBeenCalledTimes(afterLoadingCount);
    await act(async () => {
      harness.scrollProps?.onContentSizeChange?.(375, 1800);
    });
    expect(harness.scrollToEnd).toHaveBeenCalledTimes(afterLoadingCount + 1);
  });
});
