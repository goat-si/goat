// @vitest-environment jsdom
import { DatabaseSync } from "node:sqlite";
import { FleetInterestSession } from "@goat2/client/fleet-interest";
import { EnvironmentId } from "@goat2/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";
import { createSqliteSyncKvBackend, defaultHotShellKvStore } from "../../persistence/hot-shell-store";
import { lastExecutionMachine } from "../../state/lastExecutionMachine";
import { useMobileBotManage } from "../goat-bot/useMobileBotManage";
import { NewTerminalSheet } from "../terminal/NewTerminalSheet";
import { NewTaskDraftScreen } from "./NewTaskDraftScreen";

// Exercise the send and create handlers, the SQLite backend and the real terminal selection hook.
// Only the native views, the rest of the draft and the command transports are test doubles.
const io = vi.hoisted(() => ({
  start: vi.fn(),
  create: vi.fn(),
  settings: vi.fn(),
  remote: "goat2-fleet-remote:studio:cloud",
}));
vi.mock("react-native", async () => ({
  ...(await import("../terminal/rnDomTestDoubles.test-support")),
  Platform: { OS: "ios" }, TextInput: () => null, Alert: { alert: vi.fn() },
}));
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ bottom: 0 }) }));
vi.mock("react-native-keyboard-controller", () => ({}));
vi.mock("@react-navigation/native", () => ({
  CommonActions: { setParams: vi.fn() },
  useNavigation: () => ({ dispatch: vi.fn() }), useIsFocused: () => true, usePreventRemove: vi.fn(),
}));
vi.mock("@effect/atom-react", () => ({ useAtomValue: (atom: unknown) => atom === "home" ? "studio" : {} }));
vi.mock("../../state/goatBotHomeEnvironment", () => ({ mobileGoatBotHomeEnvironmentIdAtom: "home" }));
vi.mock("../../state/environments", () => ({
  useEnvironments: () => ({
    environments: ["studio", "lab"].map((environmentId) => ({
      environmentId, label: environmentId, connection: { phase: "connected" },
    })),
  }),
}));
vi.mock("../../state/hostNotificationSettingsReader", () => ({ callGoat2NotificationsCommand: "settings" }));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: (command: unknown) => command === "settings" ? io.settings : io.start,
}));
vi.mock("@goat2/client-runtime/state/runtime", async (original) => ({
  ...(await original<typeof import("@goat2/client-runtime/state/runtime")>()),
  runAtomCommand: io.create,
}));
vi.mock("../../state/channels", () => {
  const command = { permissionAtom: () => true };
  return { channelEnvironment: { createBot: command, setBotHidden: command, updateBot: command } };
});
vi.mock("../goat-bot/goatBotComputerLink", () => ({
  useGoatBotComputerConnected: () => true, goatBotComputerConnectedNow: () => true,
}));
vi.mock("../../state/entities", () => ({
  useProjects: () => [], useEnvironmentServerConfig: () => null,
  useThreadShells: () => [{
    environmentId: "studio", id: "cloud-thread", worktreePath: "/repo",
    source: { remoteMachine: { nodeId: "cloud" } },
  }],
}));
vi.mock("../../state/session", () => ({ readEnvironmentScope: () => true, useEnvironmentScope: () => true }));
vi.mock("../fleet/fleetModel", () => ({ fleetMachineIsOnline: () => true }));
vi.mock("../fleet/useFleetMachines", () => ({
  useFleetMachines: () => ["studio", "lab", io.remote].map((environmentId) => ({
    environmentId, label: environmentId, status: "online",
  })),
}));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({ themeVariables: {} }),
}));
vi.mock("../terminal/openThreadTerminal", () => ({}));
vi.mock("../terminal/useTerminalSummariesAcross", () => ({ useTerminalSummariesAcross: () => [] }));
vi.mock("../../components/ui/ModalSheet", () => ({
  ModalSheet: ({ children }: { children: ReactNode }) => <section>{children}</section>,
}));
vi.mock("../../components/ui/Button", () => ({
  Button: ({ disabled }: { disabled: boolean }) => <button disabled={disabled}>Open terminal</button>,
}));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ComposerEditor", () => ({}));
vi.mock("../../components/ComposerToolbar", () => ({ ComposerInlineControl: () => null }));
vi.mock("../../components/ui/AppBar", () => ({}));
vi.mock("../../components/ui/AppText", async () => ({
  AppText: (await import("../terminal/rnDomTestDoubles.test-support")).Text,
}));
vi.mock("../../components/ui/Dialog", () => ({ alert: vi.fn() }));
vi.mock("../../components/ui/ScreenScrollView", () => ({}));
vi.mock("../../native/NativeScrollViewMarker", () => ({}));
vi.mock("../../native/native-glass", () => ({}));
vi.mock("../../lib/uuid", () => ({ uuidv4: () => "id" }));
vi.mock("../../lib/commandMetadata", () => ({ makeTurnCommandMetadata: () => ({ threadId: "draft" }) }));
vi.mock("../../lib/useThreadContextHosts", () => ({ useThreadContextHosts: () => [] }));
vi.mock("../../lib/modelOptions", () => ({
  isModelSelectionUnavailable: () => false, resolveSelectableModelSelection: () => null,
}));
vi.mock("../../state/atom-registry", () => ({ appAtomRegistry: { get: () => ({}) } }));
vi.mock("../../state/projectClones", () => ({ useProjectClone: () => null }));
vi.mock("../../state/projects", () => ({ projectEnvironment: {} }));
vi.mock("../../state/server", () => ({}));
vi.mock("../../state/threads", () => ({ threadEnvironment: { startTurn: "start", create: "create" } }));
vi.mock("../../state/sourceControl", () => ({ sourceControlEnvironment: {} }));
vi.mock("../../state/thread-outbox", () => ({}));
vi.mock("../../state/use-composer-attachment-actions", () => ({ useComposerAttachmentActions: () => ({}) }));
vi.mock("../../state/composerDraftOperations", () => ({ abortComposerDraftOperations: vi.fn() }));
vi.mock("../../state/use-composer-drafts", () => ({
  composerContextImportsAtom: {}, getComposerDraftSnapshot: () => ({ text: "start", attachments: [] }),
  clearComposerDraftContent: vi.fn(), scheduleUnusedComposerAttachmentCleanup: vi.fn(),
}));
vi.mock("../../state/composer-attachment-uploads", () => ({
  composerAttachmentUploadsAtom: {}, composerAttachmentUploadBlockReason: () => null,
  composerAttachmentsStillUploading: () => false,
}));
vi.mock("../../state/use-remote-environment-registry", () => ({
  useRemoteConnections: () => ({}), useRemoteEnvironmentRuntime: () => ({ connectionState: "connected" }),
}));
vi.mock("../workspace/useAndroidWorkspaceNavigation", () => ({ useWorkspaceBackNavigation: vi.fn() }));
vi.mock("../keyboard/hardwareKeyboardCommands", () => ({ useHardwareKeyboardCommand: vi.fn() }));
vi.mock("../sharing/IncomingShareProvider", () => ({ useIncomingShare: () => ({ pendingShare: null }) }));
vi.mock("./DraftEnvironmentControl", () => ({ DraftEnvironmentControl: () => null }));
vi.mock("./DraftCompactContextControls", () => ({}));
vi.mock("./DraftThreadHeader", () => ({ DraftThreadHeader: () => null }));
vi.mock("./NewTaskWorkspaceIcon", () => ({}));
vi.mock("./ProjectCloneBanner", () => ({}));
vi.mock("./useRememberThreadProject", () => ({ useRememberThreadProject: vi.fn() }));
vi.mock("./use-initial-new-task-project", () => ({ useInitialNewTaskProject: vi.fn() }));
vi.mock("./draft-thread-shell", () => ({ draftThreadShell: () => ({}) }));
vi.mock("./ThreadScreenHost", () => ({
  ThreadScreenBinding: ({ onSendMessage }: { onSendMessage: () => void }) =>
    <button onClick={onSendMessage}>Send</button>,
}));
vi.mock("./new-task-flow-provider", () => ({
  useNewTaskFlow: () => ({
    projectScopes: [], environments: [], fleetTarget: { environmentId: io.remote, label: "Cloud", status: "online" },
    selectedProject: { id: "repo", environmentId: io.remote, title: "Repo" },
    selectedModel: { instanceId: "codex", model: "example" },
    draftKey: "draft", availableBranches: [], workspaceMode: "local", loadBranches: vi.fn(),
    resolveWorkspaceSelection: () => ({ mode: "local" }), setSubmitting: vi.fn(),
    buildFleetThreadStart: () => ({
      transportEnvironmentId: "studio", input: { message: { messageId: "message" }, machine: { nodeId: "cloud" } },
    }),
  }),
}));

const primary = EnvironmentId.make("studio");
function NewBot() {
  const manage = useMobileBotManage(EnvironmentId.make("lab"), undefined, primary);
  return <button onClick={() => void manage.create({ name: "Bot" }, null, "request")}>Create</button>;
}

it("reopens the terminal on the last successful thread or bot across cold SQLite reads", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  const db = new DatabaseSync(":memory:");
  const original = { ...defaultHotShellKvStore };
  const reopen = () => Object.assign(defaultHotShellKvStore, createSqliteSyncKvBackend({
    execSync: (sql) => db.exec(sql),
    runSync: (sql, ...params) => db.prepare(sql).run(...params),
    getFirstSync: <T,>(sql: string, ...params: (string | number)[]) =>
      (db.prepare(sql).get(...params) as T | undefined) ?? null,
  }));
  const session = new FleetInterestSession(primary, primary, { openMachine: vi.fn(), setMachineInterest: vi.fn() });
  session.update([{ status: { machine: { nodeId: "cloud", name: "Cloud" }, state: "online" } }]);
  const container = document.createElement("div");
  const root = createRoot(container);
  const launch = async (screen: ReactNode, expected: string) => {
    await act(() => root.render(screen));
    await act(async () => container.querySelector("button")!.click());
    await act(() => root.render(null));
    reopen();
    await act(async () => root.render(<NewTerminalSheet onClose={vi.fn()} />));
    expect(container.querySelector('[aria-selected="true"]')?.getAttribute("data-testid"))
      .toBe("terminal-launcher-machine-" + expected);
    expect(lastExecutionMachine("lab")).toBeNull();
  };
  try {
    reopen();
    io.settings.mockResolvedValue(AsyncResult.success({ ok: true, defaultExecutionMachine: "last" }));
    const failure = AsyncResult.failure(Cause.fail(new Error("refused")));
    io.start.mockResolvedValueOnce(AsyncResult.success({ threadId: "cloud-thread" })).mockResolvedValueOnce(failure);
    io.create.mockResolvedValueOnce(failure).mockResolvedValueOnce(AsyncResult.success({ bot: { name: "Bot" } }));
    await launch(<NewTaskDraftScreen primaryHost={primary} />, io.remote);
    expect(io.start).toHaveBeenCalledWith(expect.objectContaining({ environmentId: primary }));
    await launch(<NewBot />, io.remote);
    await launch(<NewBot />, "lab");
    expect(io.create).toHaveBeenCalledTimes(2);
    await launch(<NewTaskDraftScreen primaryHost={primary} />, "lab");
    expect(io.start).toHaveBeenCalledTimes(2);
    await act(() => session.updateExecutionSettings({ canWrite: false, executionMachineReadFailed: true }));
    expect(container.querySelector('[aria-selected="true"]')).toBeNull();
    expect(container.textContent).toContain("Use this machine");
    expect(container.textContent).toContain("Choose machine");
    await act(async () => [...container.querySelectorAll("button")].find((b) => b.textContent === "Retry")!.click());
    expect(container.querySelector('[aria-selected="true"]')?.getAttribute("data-testid"))
      .toBe("terminal-launcher-machine-lab");
  } finally {
    await act(() => root.unmount());
    session.close();
    Object.assign(defaultHotShellKvStore, original);
    db.close();
  }
});
