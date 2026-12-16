import { RegistryContext } from "@effect/atom-react";
import {
  deriveThreadQueueWorkflowState,
  getUserQueuedThreadRuns,
} from "@goat2/client-runtime/state/thread-workflows";
import { EnvironmentId, ThreadId, type OrchestrationV2ThreadProjection } from "@goat2/contracts";
import { Atom, AtomRegistry } from "effect/reactivity";
import React, { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";
import {
  applyThreadCaughtUp,
  applyThreadEvent,
  applyThreadEvents,
  emptyThreadState,
  projectGoat2Thread,
} from "../../../../../packages/client-runtime/src/goat2/threadProjection";
import { hashSource } from "generaltranslation/id";
import ko from "../../i18n/translations/ko.json";
import { SafeGTContext, fallbackTranslate } from "../../i18n/safeGT";
import { buildThreadFeed } from "../../lib/threadActivity";

type LogLine = Parameters<typeof applyThreadEvents>[2][number];

const mocks = vi.hoisted(() => ({
  projectionAtom: null as unknown,
  goBack: vi.fn(),
  beginEdit: vi.fn(),
  reorderCmd: { label: "reorder" },
  promoteCmd: { label: "promote" },
  cancelCmd: { label: "cancel" },
  resumeCmd: { label: "resume" },
  setRuntimeCmd: { label: "setRuntime" },
  setInteractionCmd: { label: "setInteraction" },
  reorderSpy: vi.fn(async () => ({ _tag: "Success" as const, value: {} })),
  promoteSpy: vi.fn(async () => ({ _tag: "Success" as const, value: {} })),
  cancelSpy: vi.fn(async () => ({ _tag: "Success" as const, value: {} })),
  resumeSpy: vi.fn(async () => ({ _tag: "Success" as const, value: {} })),
  menuActions: [] as Array<{
    readonly label?: string;
    readonly actions: ReadonlyArray<{
      readonly id: string;
      readonly title: string;
      readonly attributes?: { readonly disabled?: boolean; readonly destructive?: boolean };
    }>;
    readonly onPressAction: (event: { readonly nativeEvent: { readonly event: string } }) => void;
  }>,
}));

vi.mock("react-native", () => {
  const createElement = React.createElement;
  const View = (props: { children?: ReactNode; accessibilityLabel?: string }) =>
    createElement("div", { "aria-label": props.accessibilityLabel }, props.children);
  const Text = (props: { children?: ReactNode }) => createElement("span", null, props.children);
  const Pressable = (props: {
    children?: ReactNode;
    onPress?: () => void;
    disabled?: boolean;
    accessibilityLabel?: string;
  }) =>
    createElement(
      "button",
      { disabled: props.disabled, onClick: props.onPress, "aria-label": props.accessibilityLabel },
      props.children,
    );
  return {
    View,
    Text,
    Pressable,
    ScrollView: View,
    Animated: {
      View,
      Value: class {
        setValue() {}
      },
      timing: () => ({ start: () => {} }),
    },
    Platform: { OS: "ios", Version: 26, isPad: false, select: (v: Record<string, unknown>) => v.ios ?? v.default },
    StyleSheet: { create: (v: unknown) => v },
  };
});
vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({ goBack: mocks.goBack }),
}));
vi.mock("expo-haptics", () => ({ selectionAsync: async () => undefined }));
vi.mock("expo-image", () => ({ Image: () => null }));
vi.mock("react-native-gesture-handler", () => {
  const chain = (): Record<string, unknown> =>
    new Proxy(
      {},
      {
        get: () => () => chain(),
      },
    );
  return {
    Gesture: { Pan: () => chain() },
    GestureDetector: ({ children }: { children?: ReactNode }) => children,
    GestureHandlerRootView: ({ children }: { children?: ReactNode }) =>
      React.createElement("div", null, children),
  };
});
vi.mock("react-native-gesture-handler/ReanimatedSwipeable", () => ({
  default: ({ children }: { children?: ReactNode }) => React.createElement("div", null, children),
}));
vi.mock("react-native-reanimated", () => ({
  default: {
    View: ({ children }: { children?: ReactNode }) => React.createElement("div", null, children),
  },
  ReduceMotion: { System: "system" },
  useAnimatedStyle: () => ({}),
  withTiming: (v: unknown) => v,
}));
vi.mock("react-native-screens", () => ({
  Screen: ({ children }: { children?: ReactNode }) => React.createElement("div", null, children),
  ScreenStack: ({ children }: { children?: ReactNode }) => React.createElement("div", null, children),
  ScreenStackHeaderConfig: () => null,
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 0, left: 0 }),
}));
vi.mock("../../components/FilePreviewModal", () => ({ FilePreviewModal: () => null }));
vi.mock("../../components/ui/Button", () => ({
  Button: (props: { label: string; onPress?: () => void; disabled?: boolean }) =>
    React.createElement("button", { onClick: props.onPress, disabled: props.disabled }, props.label),
}));
vi.mock("../../components/ui/AndroidScreenHeader", () => ({ AndroidSheetHeader: () => null }));
vi.mock("../../components/ui/Dialog", () => ({ alert: vi.fn() }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => React.createElement("span", null, children),
}));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/ScreenContent", () => ({
  ScreenContent: ({ children }: { children?: ReactNode }) => React.createElement("div", null, children),
}));
vi.mock("../../components/ui/Menu", () => ({
  Menu: (props: {
    accessibilityLabel?: string;
    actions: ReadonlyArray<{
      readonly id: string;
      readonly title: string;
      readonly attributes?: { readonly disabled?: boolean; readonly destructive?: boolean };
    }>;
    onPressAction: (event: { readonly nativeEvent: { readonly event: string } }) => void;
    children?: ReactNode;
  }) => {
    mocks.menuActions.push({
      label: props.accessibilityLabel,
      actions: props.actions,
      onPressAction: props.onPressAction,
    });
    return React.createElement("div", { "data-menu": props.accessibilityLabel }, props.children);
  },
}));
vi.mock("../../lib/useUniwindTheme", () => ({
  useUniwindTheme: () => ({ "--color-sheet": "#fff", "--color-foreground": "#000" }),
}));
vi.mock("../../native/StackHeader", () => ({
  NativeStackScreenOptions: () => null,
  nativeHeaderScrollEdgeEffects: () => undefined,
}));
vi.mock("../../state/assets", () => ({ useAssetUrl: () => null }));
vi.mock("../../state/entities", () => ({
  useQuietThreadShell: () => ({
    environmentId: EnvironmentId.make("env-1"),
    id: ThreadId.make("thr-busy"),
    title: "Stopped Thread",
    runtimeMode: "full-access",
    interactionMode: "default",
    modelSelection: { instanceId: "codex", model: "gpt-5.4" },
  }),
}));
vi.mock("../../state/query", () => ({ useEnvironmentQuery: () => ({ data: undefined }) }));
vi.mock("../../state/server", async () => {
  const { Atom: A } = await import("effect/reactivity");
  const configAtom = A.make(null);
  return {
    serverEnvironment: {
      configValueAtom: () => configAtom,
      scheduledTasksLive: () => null,
    },
  };
});
vi.mock("../../state/queued-run-edit", () => ({
  beginQueuedRunEdit: mocks.beginEdit,
  useQueuedRunEdit: () => null,
}));
vi.mock("../../state/use-composer-drafts", () => ({
  useComposerDraftSettings: () => ({ modelSelection: null }),
}));
vi.mock("../layout/AdaptiveWorkspaceLayout", () => ({
  useAdaptiveWorkspaceLayout: () => ({ layout: { usesSplitView: false } }),
}));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: (cmd: unknown) => {
    if (cmd === mocks.reorderCmd) return mocks.reorderSpy;
    if (cmd === mocks.promoteCmd) return mocks.promoteSpy;
    if (cmd === mocks.cancelCmd) return mocks.cancelSpy;
    if (cmd === mocks.resumeCmd) return mocks.resumeSpy;
    return vi.fn(async () => ({ _tag: "Success" as const, value: {} }));
  },
}));

const projectionAtom = Atom.make<OrchestrationV2ThreadProjection | null>(null);
const snapshotAtom = Atom.make(null);
const statusAtom = Atom.make("ready");
const pendingRequestsAtom = Atom.make({ approvals: [], userInputs: [] });
const queueWorkflowAtom = Atom.make((get) => {
  const projection = get(projectionAtom);
  return projection === null ? null : deriveThreadQueueWorkflowState(projection);
});
const queuedCountAtom = Atom.make((get) => {
  const projection = get(projectionAtom);
  return projection === null ? 0 : getUserQueuedThreadRuns(projection).length;
});
const quietThreadAtom = Atom.make((get) => {
  const projection = get(projectionAtom);
  return projection === null ? null : { projection };
});

vi.mock("../../state/threads", () => ({
  environmentThreadDetails: {
    queueWorkflowAtom: () => queueWorkflowAtom,
    queuedCountAtom: () => queuedCountAtom,
    pendingRequestsAtom: () => pendingRequestsAtom,
    statusAtom: () => statusAtom,
    quietThreadAtom: () => quietThreadAtom,
  },
  threadEnvironment: {
    snapshotAtom: () => snapshotAtom,
    reorderQueuedRun: mocks.reorderCmd,
    promoteQueuedRun: mocks.promoteCmd,
    cancelQueuedRun: mocks.cancelCmd,
    resumeThreadQueue: mocks.resumeCmd,
    setRuntimeMode: mocks.setRuntimeCmd,
    setInteractionMode: mocks.setInteractionCmd,
  },
}));

import { ThreadQueueSheet, useThreadQueuedCount } from "./ThreadQueueControl";

const ENV = EnvironmentId.make("env-1");
const THREAD = ThreadId.make("thr-busy");
const AT1 = "2026-12-03T10:00:00.000Z";
const AT2 = "2026-12-03T10:00:10.000Z";
const AT3 = "2026-12-03T10:00:20.000Z";
const AT4 = "2026-12-03T10:00:30.000Z";

const makeLine = <T extends LogLine["type"]>(
  seq: number,
  body: Extract<LogLine, { type: T }>,
): LogLine => ({ ...body, v: 1, seq, at: body.at ?? AT1 });

function renderQueueScreen(registry: AtomRegistry.AtomRegistry, korean = false) {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const target = { environmentId: ENV, threadId: THREAD };

  const Probe = () => {
    const count = useThreadQueuedCount(target);
    return (
      <div>
        <span data-testid="queue-pill-count">{count} queued</span>
        <ThreadQueueSheet route={{ key: "ThreadQueue", name: "ThreadQueue", params: target } as never} />
      </div>
    );
  };

  const render = async () => {
    mocks.menuActions.length = 0;
    await act(async () => {
      root.render(
        <RegistryContext value={registry}>
          <SafeGTContext value={(source, options) => {
            const key = hashSource({ source, dataFormat: "ICU" });
            const message = korean ? (ko as Record<string, string>)[key] : undefined;
            return fallbackTranslate(message ?? source, options);
          }}>
            <Probe />
          </SafeGTContext>
        </RegistryContext>,
      );
    });
  };

  const unmount = async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
  };

  return { container, render, unmount };
}

describe("ThreadQueueControl GOAT 2 queued input projection", () => {
  beforeEach(() => {
    mocks.goBack.mockReset();
    mocks.beginEdit.mockReset();
    mocks.reorderSpy.mockClear();
    mocks.cancelSpy.mockClear();
    mocks.promoteSpy.mockClear();
    mocks.resumeSpy.mockClear();
    mocks.menuActions.length = 0;
  });

  it("keeps two queued inputs in ThreadQueueControl and out of the timeline until the first run starts", async () => {
    const registry = AtomRegistry.make();
    const lines: LogLine[] = [
      makeLine(1, {
        type: "thread.created",
        kind: "human",
        title: "Inbox Watch",
        projectId: "proj-1",
        botId: null,
        parent: null,
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-5.4" },
          runtimeMode: "full-access",
          cwd: "/repo",
        },
        followUpMode: "followup",
        v: 1,
        seq: 1,
        at: AT1,
      }),
      makeLine(2, {
        type: "run.started",
        runId: "run-active",
        generation: 1,
        engineRef: null,
        inputIds: [],
        v: 1,
        seq: 2,
        at: AT1,
      }),
      makeLine(3, {
        type: "input.accepted",
        inputId: "in-q1",
        clientRequestId: "cr-q1",
        from: { kind: "user" },
        mode: "followup",
        text: "First scheduled inbox check",
        v: 1,
        seq: 3,
        at: AT2,
      }),
      makeLine(4, {
        type: "input.accepted",
        inputId: "in-q2",
        clientRequestId: "cr-q2",
        from: { kind: "user" },
        mode: "followup",
        text: "Second scheduled inbox check",
        v: 1,
        seq: 4,
        at: AT3,
      }),
    ];

    let state = applyThreadEvents(emptyThreadState(THREAD), THREAD, lines);
    const busyProjection = projectGoat2Thread(state, { environmentId: ENV });
    registry.set(projectionAtom, busyProjection);

    // Timeline feed must NOT show either queued input as a sent message.
    const busyFeed = buildThreadFeed(busyProjection.visibleTurnItems);
    const busyUserMessages = busyFeed.filter(
      (entry) => entry.type === "message" && entry.message.role === "user",
    );
    expect(busyUserMessages).toHaveLength(0);

    const view = renderQueueScreen(registry);
    try {
      await view.render();

      // Queue pill and ThreadQueueSheet show both queued inputs.
      expect(view.container.querySelector('[data-testid="queue-pill-count"]')?.textContent).toBe(
        "2 queued",
      );
      expect(mocks.menuActions).toHaveLength(2);
      expect(view.container.textContent).toContain("First scheduled inbox check");
      expect(view.container.textContent).toContain("Second scheduled inbox check");

      // Reorder, edit, and cancel actions dispatch through host-backed commands.
      await act(async () => {
        mocks.menuActions[0]?.onPressAction({ nativeEvent: { event: "down" } });
      });
      expect(mocks.reorderSpy).toHaveBeenCalledWith({
        environmentId: ENV,
        threadId: THREAD,
        input: { threadId: THREAD, runId: "in-q1", beforeRunId: null },
      });

      await act(async () => {
        mocks.menuActions[1]?.onPressAction({ nativeEvent: { event: "remove" } });
      });
      expect(mocks.cancelSpy).toHaveBeenCalledWith({
        environmentId: ENV,
        input: { threadId: THREAD, runId: "in-q2" },
      });

      await act(async () => {
        mocks.menuActions[0]?.onPressAction({ nativeEvent: { event: "edit" } });
      });
      expect(mocks.beginEdit).toHaveBeenCalledWith(
        `${ENV}:${THREAD}`,
        expect.objectContaining({
          runId: "in-q1",
          messageId: "in-q1",
          originalText: "First scheduled inbox check",
        }),
        expect.anything(),
      );

      // Once the active run finishes and the first queued input starts its run,
      // it moves into the timeline while the second input remains in the queue control.
      state = applyThreadEvent(state, {
        type: "thread_event",
        subId: "s",
        threadId: THREAD,
        line: makeLine(5, {
          type: "run.finished",
          runId: "run-active",
          outcome: "completed",
          v: 1,
          seq: 5,
          at: AT4,
        }),
      });
      state = applyThreadEvent(state, {
        type: "thread_event",
        subId: "s",
        threadId: THREAD,
        line: makeLine(6, {
          type: "run.started",
          runId: "run-2",
          generation: 1,
          engineRef: null,
          inputIds: ["in-q1"],
          v: 1,
          seq: 6,
          at: AT4,
        }),
      });

      const afterFirstStart = projectGoat2Thread(state, { environmentId: ENV });
      await act(async () => {
        registry.set(projectionAtom, afterFirstStart);
      });
      await view.render();

      const startedFeed = buildThreadFeed(afterFirstStart.visibleTurnItems);
      const startedUserMessages = startedFeed.filter(
        (entry) => entry.type === "message" && entry.message.role === "user",
      );
      expect(startedUserMessages).toHaveLength(1);
      expect(
        startedUserMessages[0]?.type === "message" ? startedUserMessages[0].message.text : null,
      ).toBe("First scheduled inbox check");

      expect(view.container.querySelector('[data-testid="queue-pill-count"]')?.textContent).toBe(
        "1 queued",
      );
      expect(mocks.menuActions).toHaveLength(1);
      expect(view.container.textContent).not.toContain("First scheduled inbox check");
      expect(view.container.textContent).toContain("Second scheduled inbox check");
    } finally {
      await view.unmount();
    }
  });

  // Owner report 2026-12-03: three scheduled inbox prompts that fired behind a running turn showed
  // on the phone as sent messages. A firing is a System followup (scheduled_tasks/runner.rs) with
  // a "fire-" client request id; each one waits in the queue control until its own run starts.
  it("keeps scheduled System firings behind a running turn in the queue control, one timeline message per started run", async () => {
    const registry = AtomRegistry.make();
    const firing = (seq: number, n: number, at: string): LogLine =>
      makeLine(seq, {
        type: "input.accepted",
        inputId: `in-fire-${n}`,
        clientRequestId: `fire-${n}`,
        from: { kind: "system" },
        mode: "followup",
        text: `Inbox check ${n}`,
        v: 1,
        seq,
        at,
      });
    const lines: LogLine[] = [
      makeLine(1, {
        type: "thread.created",
        kind: "human",
        title: "Inbox Watch",
        projectId: "proj-1",
        botId: null,
        parent: null,
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-5.4" },
          runtimeMode: "full-access",
          cwd: "/repo",
        },
        followUpMode: "followup",
        v: 1,
        seq: 1,
        at: AT1,
      }),
      makeLine(2, {
        type: "input.accepted",
        inputId: "in-active",
        clientRequestId: "cr-active",
        from: { kind: "user" },
        mode: "followup",
        startsRun: true,
        text: "Long running task",
        v: 1,
        seq: 2,
        at: AT1,
      }),
      makeLine(3, {
        type: "run.started",
        runId: "run-active",
        generation: 1,
        engineRef: null,
        inputIds: ["in-active"],
        v: 1,
        seq: 3,
        at: AT1,
      }),
      // The engine took the running turn (fold.rs drops a finished run's inputs only once it reached the engine).
      makeLine(4, { type: "run.accepted", runId: "run-active", engineTurnRef: { driver: "codex", id: "turn-active" }, v: 1, seq: 4, at: AT1 }),
      firing(5, 1, AT2),
      firing(6, 2, AT3),
      firing(7, 3, AT3),
    ];

    let state = applyThreadEvents(emptyThreadState(THREAD), THREAD, lines);
    const busy = projectGoat2Thread(state, { environmentId: ENV });
    registry.set(projectionAtom, busy);
    const userTexts = (projection: OrchestrationV2ThreadProjection) =>
      buildThreadFeed(projection.visibleTurnItems).flatMap((entry) =>
        entry.type === "message" && entry.message.role === "user" ? [entry.message.text] : [],
      );

    // The timeline shows only the message the running turn took.
    expect(userTexts(busy)).toEqual(["Long running task"]);

    const view = renderQueueScreen(registry);
    try {
      await view.render();
      expect(view.container.querySelector('[data-testid="queue-pill-count"]')?.textContent).toBe(
        "3 queued",
      );
      expect(mocks.menuActions).toHaveLength(3);
      for (const n of [1, 2, 3]) expect(view.container.textContent).toContain(`Inbox check ${n}`);

      state = applyThreadEvents(state, THREAD, [
        makeLine(8, { type: "run.finished", runId: "run-active", outcome: "completed", v: 1, seq: 8, at: AT4 }),
        makeLine(9, {
          type: "run.started",
          runId: "run-fire-1",
          generation: 1,
          engineRef: null,
          inputIds: ["in-fire-1"],
          v: 1,
          seq: 9,
          at: AT4,
        }),
      ]);
      const afterFirst = projectGoat2Thread(state, { environmentId: ENV });
      await act(async () => {
        registry.set(projectionAtom, afterFirst);
      });
      await view.render();

      expect(userTexts(afterFirst)).toEqual(["Long running task", "Inbox check 1"]);
      expect(view.container.querySelector('[data-testid="queue-pill-count"]')?.textContent).toBe(
        "2 queued",
      );
      expect(mocks.menuActions).toHaveLength(2);
      expect(view.container.textContent).not.toContain("Inbox check 1");
      expect(view.container.textContent).toContain("Inbox check 2");
      expect(view.container.textContent).toContain("Inbox check 3");
    } finally {
      await view.unmount();
    }
  });


  // An interrupt sent during a run is admitted (startsRun) at once and heads the next run (actor.rs admits_start); its
  // run starts after the running turn stops. Web and phone draw an admitted start as that run's start, never a queue
  // row (owner decision 2026-12-07, devlog 2026-12-08-goat2-client-s4-queue-unify; the phone used to keep it queued).
  it("shows an interrupt sent during a running turn as the next run's start, never in the queue control", async () => {
    const registry = AtomRegistry.make();
    let state = applyThreadEvents(emptyThreadState(THREAD), THREAD, [
      makeLine(1, { type: "input.accepted", inputId: "in-a", clientRequestId: "cr-a", from: { kind: "user" }, mode: "followup", startsRun: true, text: "Long running task", v: 1, seq: 1, at: AT1 }),
      makeLine(2, { type: "run.started", runId: "run-a", generation: 1, engineRef: null, inputIds: ["in-a"], v: 1, seq: 2, at: AT1 }),
      makeLine(3, { type: "run.accepted", runId: "run-a", engineTurnRef: { driver: "codex", id: "turn-a" }, v: 1, seq: 3, at: AT1 }),
      makeLine(4, { type: "input.accepted", inputId: "in-int", clientRequestId: "cr-int", from: { kind: "user" }, mode: "interrupt", startsRun: true, text: "Stop and do this instead", v: 1, seq: 4, at: AT2 }),
    ]);
    const userTexts = (projection: OrchestrationV2ThreadProjection) =>
      buildThreadFeed(projection.visibleTurnItems).flatMap((entry) =>
        entry.type === "message" && entry.message.role === "user" ? [entry.message.text] : [],
      );
    const stopping = projectGoat2Thread(state, { environmentId: ENV });
    registry.set(projectionAtom, stopping);
    expect(userTexts(stopping)).toEqual(["Long running task", "Stop and do this instead"]);

    const view = renderQueueScreen(registry);
    try {
      await view.render();
      expect(view.container.querySelector('[data-testid="queue-pill-count"]')?.textContent).toBe("0 queued");

      // The old run has ended; the interrupt's own run has not started yet (permit, process start).
      state = applyThreadEvents(state, THREAD, [
        makeLine(5, { type: "run.finished", runId: "run-a", outcome: "interrupted", v: 1, seq: 5, at: AT3 }),
      ]);
      const between = projectGoat2Thread(state, { environmentId: ENV });
      await act(async () => {
        registry.set(projectionAtom, between);
      });
      await view.render();
      expect(userTexts(between)).toEqual(["Long running task", "Stop and do this instead"]);
      expect(view.container.querySelector('[data-testid="queue-pill-count"]')?.textContent).toBe("0 queued");

      state = applyThreadEvents(state, THREAD, [
        makeLine(6, { type: "run.started", runId: "run-int", generation: 1, engineRef: null, inputIds: ["in-int"], v: 1, seq: 6, at: AT3 }),
      ]);
      const started = projectGoat2Thread(state, { environmentId: ENV });
      await act(async () => {
        registry.set(projectionAtom, started);
      });
      await view.render();
      expect(userTexts(started)).toEqual(["Long running task", "Stop and do this instead"]);
      expect(view.container.querySelector('[data-testid="queue-pill-count"]')?.textContent).toBe("0 queued");
    } finally {
      await view.unmount();
    }
  });


  it("hydrates Fold.queuedInputs from thread_caught_up into ThreadQueueControl without polluting the timeline", async () => {
    const registry = AtomRegistry.make();
    const state = applyThreadCaughtUp(emptyThreadState(THREAD), {
      type: "thread_caught_up",
      subId: "s",
      threadId: THREAD,
      cursor: { epoch: "ep-1", seq: 40 },
      fold: {
        activeRunId: "run-live",
        activeRunStartedAt: AT1,
        activeRunInputIds: ["in-active"],
        activeRunReachedEngine: true,
        queuedInputs: [
          {
            inputId: "in-fold-1",
            text: "Fold queued alpha",
            mode: "followup",
            source: { kind: "user" },
          },
          {
            inputId: "in-fold-2",
            text: "Fold queued beta",
            mode: "followup",
            source: { kind: "system" },
          },
        ],
        heldInputs: [],
        openRequests: [],
        runningChildIds: [],
        lastRunOutcome: null,
        counters: { runs: 1, items: 5, inputs: 3 },
      },
    });

    const projection = projectGoat2Thread(state, { environmentId: ENV });
    registry.set(projectionAtom, projection);

    const feed = buildThreadFeed(projection.visibleTurnItems);
    expect(
      feed.filter((entry) => entry.type === "message" && entry.message.role === "user"),
    ).toHaveLength(0);

    const view = renderQueueScreen(registry);
    try {
      await view.render();
      expect(view.container.querySelector('[data-testid="queue-pill-count"]')?.textContent).toBe(
        "2 queued",
      );
      expect(mocks.menuActions).toHaveLength(2);
      expect(view.container.textContent).toContain("Fold queued alpha");
      expect(view.container.textContent).toContain("Fold queued beta");
    } finally {
      await view.unmount();
    }
  });

  it("exposes Queue paused and Resume queue after Stop holds pending queued inputs", async () => {
    const registry = AtomRegistry.make();
    const lines: LogLine[] = [
      makeLine(1, {
        type: "thread.created",
        kind: "human",
        title: "Stopped Thread",
        projectId: "proj-1",
        botId: null,
        parent: null,
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-5.4" },
          runtimeMode: "full-access",
          cwd: "/repo",
        },
        followUpMode: "followup",
        v: 1,
        seq: 1,
        at: AT1,
      }),
      makeLine(2, {
        type: "run.started",
        runId: "run-1",
        generation: 1,
        engineRef: null,
        inputIds: [],
        v: 1,
        seq: 2,
        at: AT1,
      }),
      makeLine(3, {
        type: "input.accepted",
        inputId: "in-held-1",
        clientRequestId: "cr-h1",
        from: { kind: "user" },
        mode: "followup",
        text: "Held follow-up after Stop",
        v: 1,
        seq: 3,
        at: AT2,
      }),
      makeLine(4, {
        type: "input.accepted",
        inputId: "in-held-2",
        clientRequestId: "cr-h2",
        from: { kind: "user" },
        mode: "followup",
        text: "Second held follow-up",
        v: 1,
        seq: 4,
        at: AT2,
      }),
      makeLine(5, {
        type: "run.finished",
        runId: "run-1",
        outcome: "interrupted",
        reason: "Stopped by user",
        v: 1,
        seq: 5,
        at: AT3,
      }),
    ];

    const state = applyThreadEvents(emptyThreadState(THREAD), THREAD, lines);
    const projection = projectGoat2Thread(state, { environmentId: ENV });
    expect(projection.runs.find((r) => r.id === "in-held-1")).toMatchObject({
      status: "queued",
      queueHeld: true,
    });
    registry.set(projectionAtom, projection);

    const view = renderQueueScreen(registry, true);
    try {
      await view.render();
      const sendNow = [...view.container.querySelectorAll("button")].find((button) => button.textContent === "지금 보내기");
      expect(sendNow).toBeDefined();
      let finish!: (value: { _tag: "Success"; value: object }) => void;
      mocks.resumeSpy.mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
      await act(async () => { sendNow?.click(); sendNow?.click(); });
      expect(sendNow?.disabled).toBe(true);
      // GOAT 2 resume_queue carries no run: a runId maps to queued-run.start, which GOAT 2 hosts refuse.
      expect(mocks.resumeSpy).toHaveBeenCalledWith({ environmentId: ENV, threadId: THREAD, input: { threadId: THREAD } });
      expect(mocks.resumeSpy).toHaveBeenCalledTimes(1);
      expect(mocks.reorderSpy).not.toHaveBeenCalled();
      await act(async () => finish({ _tag: "Success", value: {} }));
      expect(sendNow?.disabled).toBe(false);
      mocks.resumeSpy.mockClear();
      // A later message moves to the head first, so the queue resumes with the message the person chose.
      const secondSendNow = [...view.container.querySelectorAll("button")].filter((button) => button.textContent === "지금 보내기")[1];
      expect(secondSendNow).toBeDefined();
      await act(async () => { secondSendNow?.click(); });
      expect(mocks.reorderSpy).toHaveBeenCalledWith({
        environmentId: ENV,
        threadId: THREAD,
        input: { threadId: THREAD, runId: "in-held-2", beforeRunId: "in-held-1" },
      });
      expect(mocks.resumeSpy).toHaveBeenCalledWith({ environmentId: ENV, threadId: THREAD, input: { threadId: THREAD } });
      expect(mocks.resumeSpy).toHaveBeenCalledTimes(1);
      mocks.resumeSpy.mockClear();
      expect(view.container.textContent).toContain("Queue paused");
      const resumeButton = [...view.container.querySelectorAll("button")].find(
        (button) => button.textContent === "Resume queue",
      );
      expect(resumeButton).toBeDefined();
      await act(async () => {
        resumeButton?.click();
      });
      expect(mocks.resumeSpy).toHaveBeenCalledTimes(1);
    } finally {
      await view.unmount();
    }
  });
});
