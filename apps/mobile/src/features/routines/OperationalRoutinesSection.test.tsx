// @vitest-environment jsdom
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
import {
  EnvironmentId,
  ProjectId,
  ProviderInstanceId,
  ScheduledTaskId,
  type ScheduledTask,
} from "@goat2/contracts";
import { AsyncResult } from "effect/reactivity";
import React, { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import type { ConfirmDialogRequest } from "../../components/ui/Dialog.types";
import type { SettingsTarget } from "../settings/settings-environment-filter";

const state = vi.hoisted(() => ({
  query: {
    data: null as { tasks: ReadonlyArray<ScheduledTask>; timeZone?: string } | null,
    error: null as string | null,
    refresh: vi.fn(),
  },
  canToggle: true,
  canRunNow: true,
  setEnabled: vi.fn(),
  runNow: vi.fn(),
  confirmRequests: [] as ConfirmDialogRequest[],
}));

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Text: ({
    children,
    accessibilityRole,
  }: {
    children?: ReactNode;
    accessibilityRole?: string;
  }) => <span role={accessibilityRole === "alert" ? "alert" : undefined}>{children}</span>,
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
  Switch: ({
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

vi.mock("../../components/ui/AppText", () => ({
  AppText: ({
    children,
    accessibilityRole,
  }: {
    children?: ReactNode;
    accessibilityRole?: string;
  }) => <span role={accessibilityRole === "alert" ? "alert" : undefined}>{children}</span>,
}));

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

vi.mock("../../components/EnvironmentMachineSymbol", () => ({
  EnvironmentMachineSymbol: () => null,
}));

vi.mock("../settings/components/SettingsSection", () => ({
  SettingsSection: ({
    title,
    footer,
    children,
  }: {
    title?: string;
    footer?: string;
    children?: ReactNode;
  }) => (
    <section>
      {title ? <h2>{title}</h2> : null}
      {children}
      {footer ? <footer>{footer}</footer> : null}
    </section>
  ),
}));

vi.mock("../../components/ui/Dialog", () => ({
  confirm: (request: ConfirmDialogRequest) => {
    state.confirmRequests.push(request);
  },
  alert: vi.fn(),
}));

vi.mock("@effect/atom-react", () => ({
  useAtomValue: (atom: unknown) => {
    if (atom === "toggle-perm") return state.canToggle;
    if (atom === "run-perm") return state.canRunNow;
    return true;
  },
}));

vi.mock("../../state/query", () => ({
  useEnvironmentQuery: () => state.query,
}));

vi.mock("../../state/server", () => ({
  serverEnvironment: {
    scheduledTasksLive: () => "scheduled-tasks-live",
    setScheduledTaskEnabled: {
      id: "set-enabled",
      permissionAtom: () => "toggle-perm",
    },
    runScheduledTaskNow: {
      id: "run-now",
      permissionAtom: () => "run-perm",
    },
  },
}));

vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: (cmd: { id: string }) =>
    cmd.id === "set-enabled" ? state.setEnabled : state.runNow,
}));

import { OperationalRoutinesSection } from "./OperationalRoutinesSection";

const ENV_ID = EnvironmentId.make("mac-studio-1");
const TARGET = {
  environmentId: ENV_ID,
  label: "Mac Studio",
  entry: {
    target: {
      _tag: "Goat2PenConnectionTarget",
      environmentId: ENV_ID,
      label: "Mac Studio",
    },
  },
  serverConfig: {
    environment: {
      environmentId: ENV_ID,
      label: "Mac Studio",
      platform: { os: "darwin", arch: "arm64" },
      serverVersion: "2.0.0",
    },
  },
} as unknown as SettingsTarget;

const makeTask = (overrides: Partial<ScheduledTask> = {}): ScheduledTask => ({
  id: ScheduledTaskId.make("task-1"),
  title: "Morning digest",
  prompt: "Summarize overnight checks",
  enabled: true,
  schedule: { type: "fixed_time", timeOfDay: "09:00", weekdays: [1, 2, 3, 4, 5] },
  projectId: ProjectId.make("proj-1"),
  threadId: null,
  workspaceStrategy: { type: "root" },
  modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "default" },
  runtimeMode: "full-access",
  interactionMode: "default",
  createdBy: "user",
  creationSource: "server",
  createdAt: "2026-12-01T00:00:00.000Z",
  updatedAt: "2026-12-01T00:00:00.000Z",
  nextRunAt: "2026-12-03T09:00:00.000Z",
  lastRunAt: "2026-12-02T09:00:00.000Z",
  lastRunStatus: "succeeded",
  lastRunError: null,
  runCount: 3,
  ...overrides,
});

describe("OperationalRoutinesSection", () => {
  let container: HTMLDivElement;
  let root: ReturnType<typeof createRoot>;

  beforeEach(() => {
    state.query = { data: null, error: null, refresh: vi.fn() };
    state.canToggle = true;
    state.canRunNow = true;
    state.setEnabled.mockReset();
    state.runNow.mockReset();
    state.confirmRequests = [];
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

  const renderSection = async (projectIds: readonly ProjectId[] | null = null) => {
    await act(async () => {
      root.render(
        <OperationalRoutinesSection
          environment={TARGET}
          now={Date.parse("2026-12-02T10:00:00.000Z")}
          projectIds={projectIds}
        />,
      );
    });
  };

  it("renders loading, error with retry, and empty states with desktop-only disclosure", async () => {
    await renderSection();
    expect(container.textContent).toContain("Loading routines…");
    expect(container.textContent).toContain("Create, edit, or delete routines on desktop.");

    state.query = { data: null, error: "Pen stream closed", refresh: vi.fn() };
    await renderSection();
    expect(container.textContent).toContain("Could not load routines.");
    expect(container.textContent).toContain("Pen stream closed");
    const retryBtn = [...container.querySelectorAll("button")].find(
      (btn) => btn.textContent === "Try again",
    );
    expect(retryBtn).toBeDefined();
    await act(async () => {
      retryBtn?.click();
    });
    expect(state.query.refresh).toHaveBeenCalledOnce();

    state.query = { data: { tasks: [] }, error: null, refresh: vi.fn() };
    await renderSection();
    expect(container.textContent).toContain("No routines on Mac Studio yet.");
  });

  it("toggles enabled-only, confirms Run now with explicit machine name, and hides desktop-only mutations", async () => {
    const activeTask = makeTask();
    const webhookTask = makeTask({
      id: ScheduledTaskId.make("task-hook"),
      title: "PR webhook",
      enabled: false,
      schedule: { type: "webhook", signature: null },
      lastRunStatus: "failed",
      lastRunError: "Signature mismatch",
    });
    state.query = { data: { tasks: [activeTask, webhookTask] }, error: null, refresh: vi.fn() };
    state.setEnabled.mockResolvedValue(AsyncResult.success({ task: { ...activeTask, enabled: false } }));
    state.runNow.mockResolvedValue(AsyncResult.success({ task: { ...activeTask, lastRunStatus: "running" } }));

    await renderSection();
    expect(container.textContent).toContain("Morning digest");
    expect(container.textContent).toContain("Active");
    expect(container.textContent).toContain("Paused");
    expect(container.textContent).toContain("Runs on Mac Studio");
    expect(container.textContent).toContain("Run failed: Signature mismatch");
    expect(container.textContent).toContain("Create, edit, or delete routines on desktop.");
    // No desktop-only Create/Edit/Delete buttons exist
    expect(container.textContent).not.toContain("Delete");
    expect(container.textContent).not.toContain("New task");

    // Pause switch sends enabled-only update
    const pauseSwitch = container.querySelector<HTMLInputElement>(
      'input[aria-label="Pause Morning digest"]',
    );
    expect(pauseSwitch).not.toBeNull();
    await act(async () => {
      pauseSwitch?.click();
    });
    expect(state.setEnabled).toHaveBeenCalledWith({
      environmentId: ENV_ID,
      input: { id: activeTask.id, enabled: false },
    });

    // Only non-webhook routine exposes Run now
    const runButtons = [...container.querySelectorAll("button")].filter(
      (btn) => btn.textContent === "Run now",
    );
    expect(runButtons).toHaveLength(1);

    // Tapping Run now opens explicit machine confirmation BEFORE calling runScheduledTaskNow
    await act(async () => {
      runButtons[0]?.click();
    });
    expect(state.runNow).not.toHaveBeenCalled();
    expect(state.confirmRequests).toHaveLength(1);
    const confirmation = state.confirmRequests[0]!;
    expect(confirmation.title).toContain("Mac Studio");
    expect(confirmation.message).toContain("Morning digest");
    expect(confirmation.message).toContain("Mac Studio");
    expect(confirmation.confirmText).toContain("Mac Studio");

    // Confirming invokes runScheduledTaskNow
    await act(async () => {
      confirmation.onConfirm();
    });
    expect(state.runNow).toHaveBeenCalledWith({
      environmentId: ENV_ID,
      input: { id: activeTask.id },
    });
  });

  it("shows actionable error feedback when pause/resume fails", async () => {
    const activeTask = makeTask();
    state.query = { data: { tasks: [activeTask] }, error: null, refresh: vi.fn() };
    state.setEnabled.mockResolvedValue(AsyncResult.fail(new Error("Connection dropped")));

    await renderSection();
    const pauseSwitch = container.querySelector<HTMLInputElement>(
      'input[aria-label="Pause Morning digest"]',
    );
    await act(async () => {
      pauseSwitch?.click();
    });
    const alert = container.querySelector('[role="alert"]');
    expect(alert?.textContent).toContain("Could not pause routine");
    expect(alert?.textContent).toContain("Connection dropped");
  });
});
