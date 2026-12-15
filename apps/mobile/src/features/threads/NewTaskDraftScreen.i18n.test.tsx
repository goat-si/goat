// @vitest-environment jsdom
import type { ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { expect, it, vi } from "vite-plus/test";
import { SafeGTContext } from "../../i18n/safeGT";
import { NewTaskDraftScreen } from "./NewTaskDraftScreen";

vi.mock("react-native", () => ({ Platform: { OS: "ios" }, View: "div", Pressable: "button" }));
vi.mock("react-native-keyboard-controller", () => ({}));
vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({}), useIsFocused: () => true, usePreventRemove: vi.fn(),
}));
vi.mock("@effect/atom-react", () => ({ useAtomValue: () => ({}) }));
vi.mock("../../components/ComposerEditor", () => ({}));
vi.mock("../../components/ComposerToolbar", () => ({
  ComposerInlineControl: ({ label, accessibilityLabel }: { label: string; accessibilityLabel: string }) =>
    <button aria-label={accessibilityLabel}>{label}</button>,
}));
vi.mock("../../components/ui/AppBar", () => ({}));
vi.mock("../../components/ui/AppText", () => ({ AppText: "span" }));
vi.mock("../../components/ui/Dialog", () => ({}));
vi.mock("../../components/ui/ScreenScrollView", () => ({}));
vi.mock("../../native/NativeScrollViewMarker", () => ({}));
vi.mock("../../native/native-glass", () => ({}));
vi.mock("../../lib/commandMetadata", () => ({ makeTurnCommandMetadata: () => ({ threadId: "draft" }) }));
vi.mock("../../lib/useThreadContextHosts", () => ({ useThreadContextHosts: () => [] }));
vi.mock("../../state/atom-registry", () => ({}));
vi.mock("../../state/entities", () => ({ useProjects: () => [], useEnvironmentServerConfig: () => null }));
vi.mock("../../state/session", () => ({ useEnvironmentScope: () => true }));
vi.mock("../../state/projectClones", () => ({ useProjectClone: () => null }));
vi.mock("../../state/projects", () => ({ projectEnvironment: {} }));
vi.mock("../../state/server", () => ({}));
vi.mock("../../state/threads", () => ({ threadEnvironment: {} }));
vi.mock("../../state/sourceControl", () => ({ sourceControlEnvironment: {} }));
vi.mock("../../state/thread-outbox", () => ({}));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: vi.fn() }));
vi.mock("../../state/use-composer-attachment-actions", () => ({ useComposerAttachmentActions: () => ({}) }));
vi.mock("../../state/composerDraftOperations", () => ({}));
vi.mock("../../state/use-composer-drafts", () => ({ composerContextImportsAtom: {} }));
vi.mock("../../state/composer-attachment-uploads", () => ({
  composerAttachmentUploadsAtom: {},
  composerAttachmentUploadBlockReason: () => null,
  composerAttachmentsStillUploading: () => false,
}));
vi.mock("../../state/use-remote-environment-registry", () => ({
  useRemoteConnections: () => ({}),
  useRemoteEnvironmentRuntime: () => ({ connectionState: "connected" }),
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
  ThreadScreenBinding: ({ draftMode }: { draftMode: { controls: (height: number) => ReactNode } }) =>
    draftMode.controls(800),
}));
vi.mock("./new-task-flow-provider", () => ({
  useNewTaskFlow: () => ({
    projectScopes: [], environments: [], fleetTarget: null,
    selectedProject: { id: "repo", environmentId: "env", title: "Repo" },
    selectedModel: { instanceId: "codex", model: "example" },
    availableBranches: [], branchesLoading: true, workspaceMode: "local",
    isGitRepo: true, canChooseWorkspace: true, currentCheckoutBranchName: null,
  }),
}));

it("translates the branch loader in the draft composer and its accessible label", () => {
  const view = document.createElement("div");
  view.innerHTML = renderToStaticMarkup(
    <SafeGTContext value={(source) => "KO:" + source}>
      <NewTaskDraftScreen />
    </SafeGTContext>,
  );
  const branch = view.querySelectorAll("button")[1];
  expect(branch?.textContent).toBe("KO:Loading branches...");
  expect(branch?.getAttribute("aria-label")).toBe(branch?.textContent);
});
