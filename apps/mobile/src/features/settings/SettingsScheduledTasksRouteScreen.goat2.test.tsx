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
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import type { SettingsTarget } from "./settings-environment-filter";

const state = vi.hoisted(() => {
  (globalThis as { __DEV__?: boolean }).__DEV__ = false;
  return {
    canWrite: true,
    rotate: vi.fn(),
    rotateUrl: vi.fn(),
    upsert: vi.fn(),
    copy: vi.fn(),
    alerts: [] as Array<{
      title: string;
      message?: string;
      buttons?: Array<{ text?: string; onPress?: () => void }>;
    }>,
  };
});

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Text: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  ScrollView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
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

vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({ navigate: vi.fn(), goBack: vi.fn(), isFocused: () => true }),
  usePreventRemove: vi.fn(),
}));
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ bottom: 0 }) }));
vi.mock("@expo/ui/community/datetime-picker", () => ({ DateTimePicker: () => null }));
vi.mock("expo", () => ({}));
vi.mock("expo-crypto", () => ({ randomUUID: () => "00000000-0000-4000-8000-000000000000" }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
}));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/EnvironmentMachineSymbol", () => ({
  EnvironmentMachineSymbol: () => null,
  ENVIRONMENT_MACHINE_SYMBOLS: {},
}));
vi.mock("../../components/ui/Menu", () => ({
  Menu: (props: {
    actions: ReadonlyArray<{
      id: string;
      title: string;
      attributes?: { disabled?: boolean };
    }>;
    onPressAction: (event: { nativeEvent: { event: string } }) => void;
  }) => (
    <div>
      {props.actions.map((action) => (
        <button
          key={action.id}
          disabled={action.attributes?.disabled}
          onClick={() => props.onPressAction({ nativeEvent: { event: action.id } })}
        >
          {action.title}
        </button>
      ))}
    </div>
  ),
}));
vi.mock("../../components/ui/ScreenScrollView", () => ({ ScreenScrollView: () => null }));
vi.mock("../../components/ui/ThemedSwitch", () => ({ ThemedSwitch: () => null }));
vi.mock("../../components/ui/Button", () => ({
  Button: (props: {
    label: string;
    disabled?: boolean;
    loading?: boolean;
    onPress: () => void;
  }) => (
    <button disabled={props.disabled || props.loading} onClick={props.onPress}>
      {props.label}
    </button>
  ),
}));
vi.mock("../../components/ui/Sheet", () => ({
  Sheet: (props: { title: string; children?: ReactNode }) => (
    <section aria-label={props.title}>{props.children}</section>
  ),
}));
vi.mock("../../components/ui/Dialog", () => ({
  alert: (
    title: string,
    message?: string,
    buttons?: Array<{ text?: string; onPress?: () => void }>,
  ) => {
    state.alerts.push({ title, message, buttons });
  },
}));
vi.mock("../../components/ui/SegmentedControl", () => ({
  SegmentedControl: (props: {
    options: ReadonlyArray<{ value: string; label: string }>;
    onSelect: (value: string) => void;
  }) => (
    <div>
      {props.options.map((option) => (
        <button key={option.value} onClick={() => props.onSelect(option.value)}>
          {option.label}
        </button>
      ))}
    </div>
  ),
}));

vi.mock("@effect/atom-react", () => ({
  useAtomValue: (atom: unknown) => (atom === "write-perm" ? state.canWrite : true),
}));
vi.mock("../../state/server", () => ({
  serverEnvironment: {
    scheduledTasksLive: () => "scheduled-tasks-live",
    upsertScheduledTask: { id: "upsert", permissionAtom: () => "write-perm" },
    rotateScheduledTaskWebhookToken: { id: "rotate-url", permissionAtom: () => "operate-perm" },
    rotateScheduledTaskWebhookSecret: { id: "rotate", permissionAtom: () => "write-perm" },
    setScheduledTaskEnabled: { id: "set-enabled", permissionAtom: () => "operate-perm" },
    runScheduledTaskNow: { id: "run-now", permissionAtom: () => "operate-perm" },
    deleteScheduledTask: { id: "delete", permissionAtom: () => "write-perm" },
  },
}));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: (command: { id: string }) =>
    command.id === "rotate" ? state.rotate : command.id === "rotate-url" ? state.rotateUrl : state.upsert,
}));
vi.mock("../../state/query", () => ({
  useEnvironmentQuery: () => ({ data: { tasks: [WEBHOOK_TASK] }, error: null }),
}));
vi.mock("../../state/entities", () => ({ useEnvironmentServerConfig: () => null }));
vi.mock("../../state/session", () => ({
  readEnvironmentScope: () => true,
  usePreparedConnection: () => ({ _tag: "None" }),
  useEnvironmentsWithScope: () => new Set(),
}));
vi.mock("../../lib/copyTextWithHaptic", () => ({
  tryCopyTextWithHaptic: state.copy,
}));
vi.mock("../../state/legacy-plan-mode", () => ({ PLAN_MODE_ENABLED: false }));
vi.mock("@goat2/client-runtime/webhook-address", () => ({
  webhookAddress: (webhook: { url: string | null; path: string }) => ({
    address: webhook.url ?? webhook.path,
    copyable: webhook.url !== null,
    note: null,
  }),
}));
vi.mock("@goat2/client/scheduled-task-run", () => ({
  scheduledTaskRunPresentation: () => ({ label: "Never ran" }),
}));
vi.mock("@goat2/client-runtime/scheduledTasks", () => ({
  scheduleTimeZoneLabel: () => null,
}));
vi.mock("./useScheduledTaskBase", () => ({
  useScheduledTaskBase: () => ({
    projects: [{ id: PROJECT_ID }],
    baseLoading: false,
    worktreeBase: "",
  }),
}));
vi.mock("./ScheduledTaskFormFields", () => ({
  FormField: () => null,
  SelectRow: () => null,
}));
vi.mock("./ScheduledTaskContextSections", () => ({
  ScheduledTaskContextSections: () => null,
}));
vi.mock("./ScheduledTaskNotificationPolicySection", () => ({
  ScheduledTaskNotificationPolicySection: () => null,
}));
vi.mock("./components/ScheduledTaskPromptField", () => ({
  ScheduledTaskPromptField: () => null,
}));
vi.mock("./components/SettingsScreen", () => ({ SettingsScreen: () => null }));
vi.mock("./components/SettingsSection", () => ({
  SettingsSection: ({ children }: { children?: ReactNode }) => <section>{children}</section>,
}));
vi.mock("./components/SettingsEnvironmentFilterHeader", () => ({
  AndroidSettingsEnvironmentFilter: () => null,
  SettingsEnvironmentFilterHeader: () => null,
}));
vi.mock("./scheduled-task-editor", () => ({ useScheduledTaskEditor: () => null }));
vi.mock("./scheduled-task-editor-state", () => ({
  discardScheduledTaskEditor: vi.fn(),
  markScheduledTaskEditorSaved: vi.fn(),
  scheduledTaskEditorSessionAtom: null,
}));
vi.mock("./settings-environment-filter", () => ({
  useSettingsEnvironmentFilter: vi.fn(),
}));
vi.mock("../../state/atom-registry", () => ({ appAtomRegistry: {} }));
vi.mock("../../state/hostRoutineCrud", () => ({
  useHostRoutineCrud: () => null,
  useHostRoutineCrudCapabilities: () => new Map(),
}));
vi.mock("../../native/StackHeader", () => ({ NativeStackScreenOptions: () => null }));
vi.mock("../layout/native-glass-header-items", () => ({
  withNativeGlassHeaderItem: (item: unknown) => item,
}));
vi.mock("../voice-input/useVoiceInputController", () => ({ useVoiceInputController: vi.fn() }));
vi.mock("../routines/OperationalRoutinesSection", () => ({
  OperationalRoutinesSection: () => null,
}));

import { EnvironmentTasks, TaskForm } from "./SettingsScheduledTasksRouteScreen";
import { createDraft, editDraft } from "./scheduledTaskDraft";

const ENV_ID = EnvironmentId.make("mac-studio-1");
const PROJECT_ID = ProjectId.make("proj-1");
const MODEL = { instanceId: ProviderInstanceId.make("codex"), model: "default" };
const TARGET = {
  environmentId: ENV_ID,
  label: "Mac Studio",
  entry: { target: { _tag: "Goat2PenConnectionTarget", label: "Mac Studio" } },
  serverConfig: { environment: { label: "Mac Studio", platform: { machine: "mac" } } },
} as unknown as SettingsTarget;
const WEBHOOK_TASK: ScheduledTask = {
  id: ScheduledTaskId.make("routine-webhook"),
  title: "Pull request webhook",
  prompt: "Summarize the delivery",
  enabled: true,
  schedule: { type: "webhook", signature: null },
  projectId: PROJECT_ID,
  threadId: null,
  workspaceStrategy: { type: "root" },
  modelSelection: MODEL,
  runtimeMode: "full-access",
  interactionMode: "default",
  createdBy: "user",
  creationSource: "server",
  createdAt: "2026-12-01T00:00:00.000Z",
  updatedAt: "2026-12-01T00:00:00.000Z",
  nextRunAt: null,
  lastRunAt: null,
  lastRunStatus: "never",
  lastRunError: null,
  runCount: 0,
  webhook: {
    path: "/webhooks/routine-webhook",
    url: "https://goat2.test/webhooks/routine-webhook",
    hasSecret: true,
  },
};

/** A signed routine: the only kind whose signing secret a GOAT 2 phone rotates. */
const SIGNED_WEBHOOK_TASK: ScheduledTask = {
  ...WEBHOOK_TASK,
  schedule: {
    type: "webhook",
    signature: { header: "x-hub-signature-256", encoding: "hex", prefix: "sha256=" },
  },
};

const roots: Root[] = [];

function button(container: HTMLDivElement, label: string) {
  return [...container.querySelectorAll("button")].find(
    (candidate) => candidate.textContent === label,
  );
}

function mountForm(input?: {
  readonly capability?: boolean | null;
  readonly existingWebhook?: boolean;
  readonly signed?: boolean;
  readonly goat2Phone?: boolean;
}) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  roots.push(root);
  const draft = input?.existingWebhook
    ? editDraft(input.signed === true ? SIGNED_WEBHOOK_TASK : WEBHOOK_TASK)
    : { ...createDraft(PROJECT_ID, MODEL), title: "New routine", prompt: "Do work" };
  act(() => {
    root.render(
      <TaskForm
        environmentId={ENV_ID}
        environmentLabel="Mac Studio"
        availableTargets={[TARGET]}
        goat2Phone={input?.goat2Phone ?? true}
        mobileRoutineCrud={input?.capability === undefined ? true : input.capability}
        draft={draft}
        saving={false}
        setSaving={vi.fn()}
        dictationPending={false}
        promptField={null}
        setDraft={vi.fn()}
        onSaved={vi.fn()}
        onChangeEnvironment={vi.fn()}
      />,
    );
  });
  return container;
}

describe("GOAT 2 mobile routine editor", () => {
  beforeEach(() => {
    state.canWrite = true;
    state.rotate.mockReset();
    state.rotateUrl.mockReset();
    state.upsert.mockReset();
    state.copy.mockReset();
    state.alerts = [];
  });

  afterEach(() => {
    for (const root of roots.splice(0)) act(() => root.unmount());
    document.body.innerHTML = "";
  });

  it("hides webhook mode for a new routine and enables create with capability and permission", () => {
    const container = mountForm();
    expect(button(container, "On webhook")).toBeUndefined();
    expect(button(container, "At a time")).toBeDefined();
    expect(button(container, "Interval")).toBeDefined();
    expect(button(container, "Create task")?.disabled).toBe(false);
  });

  it.each([false, null])("keeps create disabled when the capability is %s", (capability) => {
    const container = mountForm({ capability });
    expect(button(container, "Create task")?.disabled).toBe(true);
  });

  it("keeps create disabled without settings write permission", () => {
    state.canWrite = false;
    const container = mountForm();
    expect(button(container, "Create task")?.disabled).toBe(true);
  });

  it("keeps an existing webhook visible read-only while signing-secret rotation stays available", () => {
    const container = mountForm({ existingWebhook: true, signed: true });
    expect(button(container, "On webhook")).toBeDefined();
    expect(button(container, "At a time")).toBeUndefined();
    expect(button(container, "Save changes")?.disabled).toBe(true);
    expect(button(container, "Rotate signing secret")?.disabled).toBe(false);
    // The URL token rotates at the desktop (W1-A); a phone never offers it on a GOAT 2 host.
    expect(button(container, "Rotate URL")).toBeUndefined();
    expect(container.textContent).toContain("not editing its schedule");
  });

  it("offers no rotation for a webhook authenticated by its URL token alone", () => {
    const container = mountForm({ existingWebhook: true });
    expect(button(container, "On webhook")).toBeDefined();
    expect(button(container, "Rotate signing secret")).toBeUndefined();
    expect(button(container, "Rotate URL")).toBeUndefined();
  });

  it("shows a newly minted secret once, copies it, and clears it on Done", async () => {
    state.rotate.mockResolvedValue(
      AsyncResult.success({
        task: WEBHOOK_TASK,
        webhookSecretOnce: "one-time-test-secret",
        secretAlreadyRevealed: false,
      }),
    );
    const container = mountForm({ existingWebhook: true, signed: true });
    await act(async () => button(container, "Rotate signing secret")?.click());
    const confirmation = state.alerts.at(-1)?.buttons?.find((action) => action.text === "Rotate");
    expect(confirmation).toBeDefined();
    await act(async () => confirmation?.onPress?.());

    expect(container.textContent).toContain("one-time-test-secret");
    expect(container.textContent).toContain("This secret will not be shown again. Copy it now.");
    await act(async () => button(container, "Copy secret")?.click());
    expect(state.copy).toHaveBeenCalledWith("one-time-test-secret");
    await act(async () => button(container, "Done")?.click());
    expect(container.textContent).not.toContain("one-time-test-secret");
    expect(container.querySelector('section[aria-label="Webhook signing secret"]')).toBeNull();
    expect(state.rotateUrl).not.toHaveBeenCalled();
  });

  it("shows the already-revealed note without a secret", async () => {
    state.rotate.mockResolvedValue(
      AsyncResult.success({ task: WEBHOOK_TASK, secretAlreadyRevealed: true }),
    );
    const container = mountForm({ existingWebhook: true, signed: true });
    await act(async () => button(container, "Rotate signing secret")?.click());
    await act(async () =>
      state.alerts
        .at(-1)
        ?.buttons?.find((action) => action.text === "Rotate")
        ?.onPress?.(),
    );

    expect(container.textContent).toContain(
      "This rotation already happened. Rotate again for a new secret.",
    );
    expect(container.querySelector('section[aria-label="Webhook signing secret"]')).toBeNull();
    expect(button(container, "Copy secret")).toBeUndefined();
  });

  it("enables settings-row edit and delete for a capable host with permission", async () => {
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    roots.push(root);
    const onEdit = vi.fn();
    state.upsert.mockResolvedValue(AsyncResult.success({ id: WEBHOOK_TASK.id }));
    await act(async () => {
      root.render(
        <EnvironmentTasks
          environment={TARGET}
          now={Date.parse("2026-12-02T10:00:00.000Z")}
          projectIds={null}
          onEdit={onEdit}
          goat2Phone
          mobileRoutineCrud
        />,
      );
    });

    expect(button(container, "Edit")?.disabled).toBe(false);
    expect(button(container, "Delete")?.disabled).toBe(false);
    await act(async () => button(container, "Edit")?.click());
    expect(onEdit).toHaveBeenCalledWith(WEBHOOK_TASK);
    await act(async () => button(container, "Delete")?.click());
    await act(async () =>
      state.alerts
        .at(-1)
        ?.buttons?.find((action) => action.text === "Delete")
        ?.onPress?.(),
    );
    expect(state.upsert).toHaveBeenCalledWith({
      environmentId: ENV_ID,
      input: { id: WEBHOOK_TASK.id },
    });
  });

  it.each([false, null])(
    "disables settings-row structural actions when capability is %s",
    (capability) => {
      const container = document.createElement("div");
      document.body.appendChild(container);
      const root = createRoot(container);
      roots.push(root);
      act(() => {
        root.render(
          <EnvironmentTasks
            environment={TARGET}
            now={Date.parse("2026-12-02T10:00:00.000Z")}
            projectIds={null}
            onEdit={vi.fn()}
            goat2Phone
            mobileRoutineCrud={capability}
          />,
        );
      });
      expect(button(container, "Edit")?.disabled).toBe(true);
      expect(button(container, "Delete")?.disabled).toBe(true);
    },
  );
});
