// @vitest-environment jsdom
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
import {
  EnvironmentId,
  ProjectId,
  ProviderInstanceId,
  ScheduledTaskId,
  ThreadId,
  type ScheduledTask,
} from "@goat2/contracts";
import { AsyncResult } from "effect/reactivity";
import React, { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import type { ConfirmDialogRequest } from "../../components/ui/Dialog.types";
import { MOBILE_CHECK_IN_DRAFT } from "../goat-bot/mobileCheckInDraft";

const state = vi.hoisted(() => ({
  confirmRequests: [] as ConfirmDialogRequest[],
  runAtomCommand: vi.fn(),
  presentations: new Map<string, unknown>(),
  mobileRoutineCrud: null as boolean | null,
  canWrite: true,
  navigate: vi.fn(),
}));

vi.mock("react-native", () => ({
  StyleSheet: { hairlineWidth: 1 },
  Platform: { OS: "ios" },
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Text: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  Pressable: ({
    children,
    onPress,
    disabled,
    accessibilityLabel,
  }: {
    children?: ReactNode;
    onPress?: () => void;
    disabled?: boolean;
    accessibilityLabel?: string;
  }) => (
    <button onClick={onPress} disabled={disabled} aria-label={accessibilityLabel}>
      {children}
    </button>
  ),
}));

vi.mock("react-native-svg", () => ({
  default: () => null,
  Path: () => null,
}));
vi.mock("uniwind", () => ({ withUniwind: <T,>(component: T) => component }));
vi.mock("../../components/ui/ThemedSwitch", () => ({
  ThemedSwitch: ({
    value,
    disabled,
    accessibilityLabel,
    onValueChange,
  }: {
    value?: boolean;
    disabled?: boolean;
    accessibilityLabel?: string;
    onValueChange?: (next: boolean) => void;
  }) => (
    <input
      type="checkbox"
      role="switch"
      aria-label={accessibilityLabel}
      checked={Boolean(value)}
      disabled={disabled}
      onChange={() => onValueChange?.(!value)}
    />
  ),
}));

vi.mock("../../components/ui/Dialog", () => ({
  confirm: (request: ConfirmDialogRequest) => {
    state.confirmRequests.push(request);
  },
  alert: vi.fn(),
}));

vi.mock("@effect/atom-react", () => ({
  useAtomValue: (atom: unknown) => (atom === "write-perm" ? state.canWrite : true),
}));

vi.mock("@goat2/client-runtime/state/runtime", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@goat2/client-runtime/state/runtime")>();
  return {
    ...actual,
    runAtomCommand: (...args: unknown[]) => state.runAtomCommand(...args),
  };
});

vi.mock("../../state/atom-registry", () => ({
  appAtomRegistry: {},
}));

vi.mock("../../state/server", () => ({
  serverEnvironment: {
    setScheduledTaskEnabled: { id: "set-enabled", permissionAtom: () => "perm" },
    runScheduledTaskNow: { id: "run-now", permissionAtom: () => "perm" },
    upsertScheduledTask: { id: "upsert", permissionAtom: () => "write-perm" },
    deleteScheduledTask: { id: "delete", permissionAtom: () => "write-perm" },
    botTriggerSettingsPermissionAtom: () => "perm",
  },
}));

vi.mock("../../state/hostRoutineCrud", () => ({
  useHostRoutineCrud: () => state.mobileRoutineCrud,
}));

vi.mock("../../state/environments", () => ({
  useEnvironments: () => ({
    presentationById: state.presentations,
  }),
}));

vi.mock("../goat-bot/MobileBotCheckInForm", () => ({
  MobileBotCheckInForm: () => <div data-testid="check-in-form">Check-in form</div>,
}));

vi.mock("../goat-bot/MobileRoutineRunStrip", () => ({
  MobileRoutineRunStrip: () => null,
}));

import { MobileBotRoutines } from "../goat-bot/MobileBotRoutines";

const ENV_ID = EnvironmentId.make("mac-studio-1");
const BOT_THREAD_ID = ThreadId.make("thr-bot");

const TASK: ScheduledTask = {
  id: ScheduledTaskId.make("routine-1"),
  title: "Evening digest",
  prompt: "Summarize day",
  enabled: true,
  schedule: { type: "fixed_time", timeOfDay: "18:00", weekdays: [1, 2, 3, 4, 5] },
  projectId: ProjectId.make("proj-1"),
  threadId: BOT_THREAD_ID,
  workspaceStrategy: { type: "root" },
  modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "default" },
  runtimeMode: "full-access",
  interactionMode: "default",
  createdBy: "user",
  creationSource: "server",
  createdAt: "2026-12-01T00:00:00.000Z",
  updatedAt: "2026-12-01T00:00:00.000Z",
  nextRunAt: "2026-12-03T18:00:00.000Z",
  lastRunAt: "2026-12-02T18:00:00.000Z",
  lastRunStatus: "succeeded",
  lastRunError: null,
  runCount: 2,
};

describe("MobileBotRoutines on paired GOAT 2 phone target", () => {
  let container: HTMLDivElement;
  let root: ReturnType<typeof createRoot>;

  beforeEach(() => {
    state.confirmRequests = [];
    state.runAtomCommand.mockReset();
    state.runAtomCommand.mockResolvedValue(AsyncResult.success({ task: TASK }));
    state.mobileRoutineCrud = null;
    state.canWrite = true;
    state.navigate.mockReset();
    state.presentations = new Map([
      [
        "mac-studio-1",
        {
          entry: {
            target: {
              _tag: "Goat2PenConnectionTarget",
              label: "Mac Studio",
            },
          },
          serverConfig: {
            environment: {
              label: "Mac Studio",
            },
          },
        },
      ],
    ]);
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
  });

  it.each([false, null])(
    "keeps desktop-only structural mutations when the capability is %s and confirms machine on Run now",
    async (capability) => {
      state.mobileRoutineCrud = capability;
      await act(async () => {
        root.render(
          <MobileBotRoutines
            environmentId={ENV_ID}
            connected
            botThreadId={BOT_THREAD_ID}
            botName="GOAT Bot"
            tasks={[TASK]}
            error={false}
            onRetry={vi.fn()}
            showAll={false}
            onShowAllChange={vi.fn()}
            onNewRoutine={vi.fn()}
            checkInDraft={MOBILE_CHECK_IN_DRAFT}
            onCheckInDraftChange={vi.fn()}
          />,
        );
      });

      expect(container.querySelector('[data-testid="check-in-form"]')).toBeNull();
      // New routine drafts a request in the chat, which works on a GOAT 2 phone: the note never says creating is desktop-only.
      expect(container.textContent).toContain("Edit or delete routines on desktop.");
      expect(container.textContent).not.toContain("Create, edit, or delete routines on desktop.");

      const runBtn = [...container.querySelectorAll("button")].find(
        (btn) => btn.textContent === "Run now",
      );
      expect(runBtn).toBeDefined();
      await act(async () => {
        runBtn?.click();
      });
      expect(state.runAtomCommand).not.toHaveBeenCalled();
      expect(state.confirmRequests).toHaveLength(1);
      expect(state.confirmRequests[0]?.message).toContain("Evening digest");
      expect(state.confirmRequests[0]?.message).toContain("Mac Studio");

      await act(async () => {
        state.confirmRequests[0]?.onConfirm();
      });
      expect(state.runAtomCommand).toHaveBeenCalledOnce();
    },
  );

  it("enables create, edit and delete for a capable host with settings write permission", async () => {
    state.mobileRoutineCrud = true;
    await act(async () => {
      root.render(
        <MobileBotRoutines
          environmentId={ENV_ID}
          connected
          botThreadId={BOT_THREAD_ID}
          botName="GOAT Bot"
          tasks={[TASK]}
          error={false}
          onRetry={vi.fn()}
          showAll={false}
          onShowAllChange={vi.fn()}
          onNewRoutine={vi.fn()}
          checkInDraft={MOBILE_CHECK_IN_DRAFT}
          onCheckInDraftChange={vi.fn()}
          onOpenSettings={state.navigate}
        />,
      );
    });

    expect(container.querySelector('[data-testid="check-in-form"]')).not.toBeNull();
    expect(container.textContent).not.toContain("Edit or delete routines on desktop.");
    const edit = [...container.querySelectorAll("button")].find(
      (button) => button.textContent === "Edit",
    );
    const remove = [...container.querySelectorAll("button")].find(
      (button) => button.textContent === "Delete",
    );
    expect(edit?.disabled).toBe(false);
    expect(remove?.disabled).toBe(false);

    await act(async () => edit?.click());
    expect(state.navigate).toHaveBeenCalledWith("SettingsScheduledTasks");

    state.runAtomCommand.mockResolvedValue(AsyncResult.success({ id: TASK.id }));
    await act(async () => remove?.click());
    const confirmation = state.confirmRequests.find(
      (request) => request.title === "Delete routine?",
    );
    expect(confirmation).toBeDefined();
    await act(async () => confirmation?.onConfirm());
    expect(state.runAtomCommand).toHaveBeenCalledWith(
      {},
      expect.objectContaining({ id: "delete" }),
      { environmentId: ENV_ID, input: { id: TASK.id } },
      expect.objectContaining({ reportFailure: false }),
    );
  });

  it("honestly disables structural controls when a capable host lacks settings write permission", async () => {
    state.mobileRoutineCrud = true;
    state.canWrite = false;
    await act(async () => {
      root.render(
        <MobileBotRoutines
          environmentId={ENV_ID}
          connected
          botThreadId={BOT_THREAD_ID}
          botName="GOAT Bot"
          tasks={[TASK]}
          error={false}
          onRetry={vi.fn()}
          showAll={false}
          onShowAllChange={vi.fn()}
          onNewRoutine={vi.fn()}
          checkInDraft={MOBILE_CHECK_IN_DRAFT}
          onCheckInDraftChange={vi.fn()}
        />,
      );
    });

    expect(container.querySelector('[data-testid="check-in-form"]')).toBeNull();
    expect(container.textContent).toContain(
      "Settings write permission is required on this device.",
    );
    expect(
      [...container.querySelectorAll("button")].find((button) => button.textContent === "Edit")
        ?.disabled,
    ).toBe(true);
    expect(
      [...container.querySelectorAll("button")].find((button) => button.textContent === "Delete")
        ?.disabled,
    ).toBe(true);
    expect(
      container.querySelector<HTMLInputElement>('input[aria-label="Pause Evening digest"]')
        ?.disabled,
    ).toBe(false);
  });

  it("does not flash creation controls before environment presentation resolves", async () => {
    state.presentations = new Map();
    await act(async () => {
      root.render(
        <MobileBotRoutines
          environmentId={ENV_ID}
          connected
          botThreadId={BOT_THREAD_ID}
          botName="GOAT Bot"
          tasks={[TASK]}
          error={false}
          onRetry={vi.fn()}
          showAll={false}
          onShowAllChange={vi.fn()}
          onNewRoutine={vi.fn()}
          checkInDraft={MOBILE_CHECK_IN_DRAFT}
          onCheckInDraftChange={vi.fn()}
        />,
      );
    });

    expect(container.querySelector('[data-testid="check-in-form"]')).toBeNull();
    expect(container.textContent).not.toContain("Create, edit, or delete routines on desktop.");
    expect(container.textContent).not.toContain("Edit or delete routines on desktop.");
  });

  it("an empty list points at New routine when the chat can draft, and never calls creating desktop-only", async () => {
    const empty = (onNewRoutine: (() => void) | undefined) => (
      <MobileBotRoutines
        environmentId={ENV_ID}
        connected
        botThreadId={BOT_THREAD_ID}
        botName="GOAT Bot"
        tasks={[]}
        error={false}
        onRetry={vi.fn()}
        showAll={false}
        onShowAllChange={vi.fn()}
        onNewRoutine={onNewRoutine}
        checkInDraft={MOBILE_CHECK_IN_DRAFT}
        onCheckInDraftChange={vi.fn()}
      />
    );
    await act(async () => {
      root.render(empty(vi.fn()));
    });
    // The section header's New routine is on screen in this state, so the card says how to use it.
    expect(container.textContent).toContain("No routines yet");
    expect(container.textContent).toContain(
      "Ask GOAT Bot in chat to set up a routine, or start with New routine.",
    );
    expect(container.textContent).toContain("Edit or delete routines on desktop.");
    expect(container.textContent).not.toContain("Create, edit, or delete routines on desktop.");
    expect(container.querySelector('[data-testid="check-in-form"]')).toBeNull();

    await act(async () => {
      root.render(empty(undefined));
    });
    // Without a chat that can draft there is no New routine anywhere, and the card does not name one.
    expect(container.textContent).toContain("Ask GOAT Bot in chat to set up a routine.");
    expect(container.textContent).not.toContain("New routine");
  });
});
