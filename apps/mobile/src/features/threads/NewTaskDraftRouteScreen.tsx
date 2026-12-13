import {
  useRoute,
  usePreventRemove,
  usePreventRemoveContext,
  type StaticScreenProps,
} from "@react-navigation/native";
import { useEffect, useMemo, useState } from "react";
import { View } from "react-native";
import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import { useProjects } from "../../state/entities";
import { useAtomValue } from "@effect/atom-react";
import { AsyncResult, Atom } from "effect/reactivity";
import {
  branchCheckoutRequestKey,
  type BranchCheckoutResult,
} from "./new-task-branch-checkout";
import { newTaskFlowKey } from "./new-task-flow-state";
import { newTaskBranchCheckouts as branchCheckouts } from "./new-task-branch-checkout-store";
import { EnvironmentId } from "@goat2/contracts";
import { useNewTaskEnvironmentLoading } from "./use-new-task-environment-loading";
import { resolveNewTaskBranchWorktreePath } from "./new-task-context-presentation";
import { NativeStackScreenOptions } from "../../native/StackHeader";
import { AppBar } from "../../components/ui/AppBar";
import { useWorkspaceBackNavigation } from "../workspace/useAndroidWorkspaceNavigation";

import { ThreadScreenFallback } from "./ThreadScreenHost";
import { NewTaskDraftScreen } from "./NewTaskDraftScreen";

import type { NewTaskDraftRouteParams } from "./thread-route-state";
export type { NewTaskDraftRouteParams } from "./thread-route-state";

const idleBranchCheckoutAtom = Atom.make(AsyncResult.initial<BranchCheckoutResult, never>());

export function NewTaskDraftRouteScreen({ route }: StaticScreenProps<NewTaskDraftRouteParams>) {
  const currentRoute = useRoute();
  const goBack = useWorkspaceBackNavigation();
  const params = useMemo(() => route.params ?? {}, [route.params]);
  const pendingTaskId = Array.isArray(params.pendingTaskId)
    ? params.pendingTaskId[0]
    : params.pendingTaskId;
  const draftId = Array.isArray(params.draftId) ? params.draftId[0] : params.draftId;
  const gt = useSafeGT();
  const projects = useProjects();

  const initialProjectRef = useMemo(
    () => ({
      environmentId: Array.isArray(params.environmentId)
        ? params.environmentId[0]
        : params.environmentId,
      projectId: Array.isArray(params.projectId) ? params.projectId[0] : params.projectId,
      branch: params.branch,
      worktreePath: params.worktreePath,
      cloning: (Array.isArray(params.cloning) ? params.cloning[0] : params.cloning) === "1",
    }),
    [params],
  );

  const project = projects.find(
    (candidate) =>
      candidate.environmentId === initialProjectRef.environmentId &&
      candidate.id === initialProjectRef.projectId,
  );
  const [resolvedProject, setResolvedProject] = useState<typeof project>(undefined);
  if (
    project &&
    (resolvedProject?.environmentId !== project.environmentId ||
      resolvedProject.workspaceRoot !== project.workspaceRoot)
  ) {
    setResolvedProject(project);
  }
  const flowKey = newTaskFlowKey(currentRoute);
  const previousRequest = branchCheckouts.requestForFlow(flowKey);
  const checkoutProject =
    project ??
    resolvedProject ??
    (previousRequest?.environmentId && previousRequest.workspaceRoot
      ? {
          environmentId: previousRequest.environmentId,
          workspaceRoot: previousRequest.workspaceRoot,
        }
      : undefined);
  const workspaceRoot = checkoutProject?.workspaceRoot;
  const needsPreparation = Boolean(initialProjectRef.branch && !pendingTaskId && !draftId);

  const environmentLoading = useNewTaskEnvironmentLoading(
    initialProjectRef.environmentId ? EnvironmentId.make(initialProjectRef.environmentId) : null,
  );
  const waitingForProject = !project && environmentLoading;

  const checkoutKey =
    needsPreparation &&
    initialProjectRef.branch &&
    (!waitingForProject || checkoutProject) &&
    flowKey !== undefined
      ? branchCheckoutRequestKey({
          flowKey,
          routeKey: currentRoute.key,
          environmentId: checkoutProject?.environmentId ?? null,
          workspaceRoot: checkoutProject?.workspaceRoot ?? null,
          branch: initialProjectRef.branch,
          worktreePath: initialProjectRef.worktreePath ?? null,
        })
      : null;
  const checkout = useAtomValue(
    checkoutKey === null ? idleBranchCheckoutAtom : branchCheckouts.atom(checkoutKey),
  );
  const result = AsyncResult.isSuccess(checkout) ? checkout.value : null;
  const checkoutPending = needsPreparation && result === null;
  usePreventRemove(checkoutPending, () => undefined);
  const { preventedRoutes } = usePreventRemoveContext();
  const removalBlocked = preventedRoutes[currentRoute.key]?.preventRemove === true;
  useEffect(() => {
    if (checkoutKey === null || checkoutPending || removalBlocked) return;
    branchCheckouts.release(checkoutKey);
  }, [checkoutKey, checkoutPending, removalBlocked]);

  const preparedProjectRef = useMemo(
    () =>
      result?._tag === "Success" && workspaceRoot
        ? {
            ...initialProjectRef,
            branch: result.value.name,
            worktreePath: resolveNewTaskBranchWorktreePath({
              workspaceMode: "local",
              projectCwd: workspaceRoot,
              branchWorktreePath: result.value.worktreePath,
            }),
          }
        : initialProjectRef,
    [initialProjectRef, result, workspaceRoot],
  );
  const preparingBranch = checkoutPending || (needsPreparation && result?._tag !== "Success");

  return (
    <>
      {preparingBranch ? (
        <ThreadScreenFallback>
          <NativeStackScreenOptions options={{ title: gt("New thread") }} />
          <AppBar title={gt("New thread")} onBack={goBack} sidebar={false} />
          <View className="flex-1 items-center justify-center gap-3 bg-screen">
            <AppActivityIndicator size="small" />
            <Text className="text-sm text-foreground-muted">{gt("Switching branch…")}</Text>
          </View>
        </ThreadScreenFallback>
      ) : (
        <NewTaskDraftScreen
          flowKey={flowKey}
          initialProjectRef={preparedProjectRef}
          incomingShareId={
            Array.isArray(params.incomingShareId)
              ? params.incomingShareId[0]
              : params.incomingShareId
          }
          pendingTaskId={pendingTaskId}
          draftId={draftId}
        />
      )}
    </>
  );
}
