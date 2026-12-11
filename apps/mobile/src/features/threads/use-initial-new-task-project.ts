import { AsyncResult } from "effect/reactivity";
import { appAtomRegistry } from "../../state/atom-registry";
import { mobilePreferencesAtom } from "../../state/preferences";
import { EnvironmentId } from "@goat2/contracts";
import { useNewTaskEnvironmentLoading } from "./use-new-task-environment-loading";
import { useEffect, useRef } from "react";
import { CommonActions, useIsFocused, useNavigation } from "@react-navigation/native";
import type { EnvironmentProject } from "@goat2/client-runtime/state/shell";
import { pickableProjectGroups } from "@goat2/client-runtime/state/project-grouping";
import { useWorkspaceEnvironments } from "../../state/workspace";
import { updateComposerDraftSettings } from "../../state/use-composer-drafts";
import { useWorkspaceBackNavigation } from "../workspace/useAndroidWorkspaceNavigation";
import { resolveDraftProjectSelection } from "./new-task-project-selection";
import type { useNewTaskFlow } from "./new-task-flow-provider";

export function useInitialNewTaskProject(props: {
  readonly initialProjectRef?: {
    readonly environmentId?: string;
    readonly projectId?: string;
    readonly branch?: string | null;
    readonly worktreePath?: string | null;
  };
  readonly pendingTaskId?: string;
  readonly draftId?: string;
  readonly incomingShareId?: string;
  readonly flow: ReturnType<typeof useNewTaskFlow>;
  readonly servesRoute: boolean;
  readonly projects: ReadonlyArray<EnvironmentProject>;
  readonly onMissingProject: (missing: boolean) => void;
}) {
  const {
    flow,
    servesRoute,
    projects,
    initialProjectRef,
    pendingTaskId,
    draftId,
    incomingShareId,
    onMissingProject,
  } = props;
  const { projectScopes, selectedProject, selectedProjectKey, setProject } = flow;
  const navigation = useNavigation();
  const isFocused = useIsFocused();
  const goBack = useWorkspaceBackNavigation();
  const environments = useWorkspaceEnvironments();
  const environmentLoading = useNewTaskEnvironmentLoading(
    initialProjectRef?.environmentId ? EnvironmentId.make(initialProjectRef.environmentId) : null,
  );
  const appliedInitialProjectKeyRef = useRef<string | null>(null);
  const initialPickerRef = useRef<"opening" | "open" | "dismissed" | null>(null);
  const lastInitialProjectRefRef = useRef(initialProjectRef);

  // oxlint-disable-next-line goat/react-effect-budget -- Applies route selection and coordinates the initial project picker.
  useEffect(() => {
    if (!servesRoute || pendingTaskId || draftId) {
      return;
    }
    if (lastInitialProjectRefRef.current !== initialProjectRef) {
      lastInitialProjectRefRef.current = initialProjectRef;
      appliedInitialProjectKeyRef.current = null;
    }
    const initialEnvironmentId = initialProjectRef?.environmentId;
    const initialProjectId = initialProjectRef?.projectId;
    if (initialEnvironmentId && initialProjectId) {
      const directProject =
        projects.find(
          (project) =>
            project.environmentId === initialEnvironmentId && project.id === initialProjectId,
        ) ?? null;

      if (directProject) {
        // Apply the route project once or picker changes would immediately revert.
        const directProjectKey = `${directProject.environmentId}:${directProject.id}`;
        if (appliedInitialProjectKeyRef.current === directProjectKey) {
          return;
        }
        if (initialProjectRef?.branch) {
          if (
            selectedProject?.environmentId !== directProject.environmentId ||
            selectedProject.id !== directProject.id
          ) {
            setProject(directProject);
            return;
          }
          if (!flow.draftKey) return;
          // Checkout completed before mount; local mode reuses it while worktree mode would create another.
          updateComposerDraftSettings(flow.draftKey, {
            workspaceSelection: {
              mode: "local",
              branch: initialProjectRef.branch,
              worktreePath: initialProjectRef.worktreePath ?? null,
              startFromOrigin: false,
            },
          });
        }
        appliedInitialProjectKeyRef.current = directProjectKey;
        if (
          selectedProject?.environmentId === directProject.environmentId &&
          selectedProject.id === directProject.id
        ) {
          return;
        }
        setProject(directProject);
        return;
      }

      if (!environmentLoading) {
        onMissingProject(true);
      }
      return;
    }

    if (initialPickerRef.current === "opening" && !isFocused) initialPickerRef.current = "open";
    const preferences = appAtomRegistry.get(mobilePreferencesAtom);
    const saved = AsyncResult.isSuccess(preferences) ? preferences.value : undefined;
    const selection = resolveDraftProjectSelection(
      selectedProjectKey,
      projects,
      pickableProjectGroups(projectScopes),
      {
        incomingShareId,
        useLastProject: saved?.useLastProjectForNewThreads,
        lastProject: saved?.lastThreadProject,
        pickerClosed: initialPickerRef.current === "open" && isFocused,
        connectedEnvironmentIds: new Set(
          environments
            .filter((environment) => environment.connectionState === "connected")
            .map((environment) => environment.environmentId),
        ),
      },
    );
    if (selection.kind === "preserve") {
      initialPickerRef.current = null;
      return;
    }
    if (selection.kind === "select") {
      setProject(selection.project);
      return;
    }

    if (selection.kind === "dismiss") {
      initialPickerRef.current = "dismissed";
      goBack();
      return;
    }
    if (initialPickerRef.current !== null) return;
    initialPickerRef.current = "opening";
    navigation.dispatch(CommonActions.navigate("NewTaskProject", { incomingShareId }));
  }, [
    servesRoute,
    isFocused,
    goBack,
    environments,
    environmentLoading,
    onMissingProject,
    projectScopes,
    projects,
    flow.draftKey,
    initialProjectRef,
    incomingShareId,
    pendingTaskId,
    draftId,
    navigation,
    selectedProject,
    selectedProjectKey,
    setProject,
  ]);
}
