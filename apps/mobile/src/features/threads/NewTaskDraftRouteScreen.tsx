import {
  useRoute,
  usePreventRemove,
  usePreventRemoveContext,
  type StaticScreenProps,
} from "@react-navigation/native";
import { useEffectEvent, useEffect, useMemo, useState } from "react";
import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { AppText as Text } from "../../components/ui/AppText";
import { ScreenScrollView } from "../../components/ui/ScreenScrollView";
import { useSafeGT } from "../../i18n/safeGT";
import { useProjects } from "../../state/entities";
import { useAtomValue } from "@effect/atom-react";
import { AsyncResult, Atom } from "effect/reactivity";
import { branchCheckoutRequestKey, type BranchCheckoutResult } from "./new-task-branch-checkout";
import { newTaskFlowKey } from "./new-task-flow-state";
import { newTaskBranchCheckouts as branchCheckouts } from "./new-task-branch-checkout-store";
import { EnvironmentId } from "@goat2/contracts";
import { useNewTaskEnvironmentLoading } from "./use-new-task-environment-loading";
import { resolveNewTaskBranchWorktreePath } from "./new-task-context-presentation";
import { NativeHeaderTopInset } from "../../native/NativeHeaderTopInset";
import { NativeStackScreenOptions } from "../../native/StackHeader";
import { AppBar } from "../../components/ui/AppBar";
import { useWorkspaceBackNavigation } from "../workspace/useAndroidWorkspaceNavigation";

import { ThreadScreenFallback } from "./ThreadScreenHost";
import { useNewTaskFlow } from "./new-task-flow-provider";
import { draftUsesDefaultMachine } from "./thread-route-state";
import { MachineNotice, machineBlockMessage } from "../../components/ui/MachinePicker";
import { useExecutionMachine } from "../../state/execution-machine/useExecutionMachine";
import { parseRemoteMachineKey } from "../../lib/fleetMachineKey";
import { NO_PROJECT_START_LOCATION_ID } from "./new-task-start-locations";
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
  const host = useExecutionMachine();
  const flow = useNewTaskFlow();
  const [picked, setPicked] = useState<EnvironmentId | null>(null);
  const [failed, setFailed] = useState<EnvironmentId | null>(null);
  const explicitFleet =
    !draftId &&
    !pendingTaskId &&
    !params.defaultMachine &&
    initialProjectRef.projectId === NO_PROJECT_START_LOCATION_ID &&
    initialProjectRef.environmentId &&
    parseRemoteMachineKey(EnvironmentId.make(initialProjectRef.environmentId))
      ? EnvironmentId.make(initialProjectRef.environmentId)
      : null;
  const automatic = draftUsesDefaultMachine(params) || explicitFleet !== null;
  const waiting = automatic && flowKey === flow.flowKey && !flow.selectedEnvironmentChosen;
  const target = picked ?? explicitFleet ?? host.environmentId;
  const initialize = useEffectEvent((id: EnvironmentId, current: () => boolean) =>
    flow.initializeMachine(id, project ?? null, current),
  );
  // oxlint-disable-next-line goat/react-effect-budget -- open a fresh draft's fleet options once, ignoring a superseded response
  useEffect(() => {
    if (!waiting || target === null || failed === target) return;
    let current = true;
    void initialize(target, () => current).then((ok) => {
      if (current && !ok) setFailed(target);
    });
    return () => {
      current = false;
    };
  }, [waiting, target, failed]);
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

  const preparedProjectRef =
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
      : initialProjectRef;
  const preparingBranch = checkoutPending || (needsPreparation && result?._tag !== "Success");

  if (waiting) {
    const message =
      failed !== null && failed === target
        ? gt("Could not open {machine}", {
            machine: host.machines.find((m) => m.environmentId === target)?.name ?? target,
          })
        : (machineBlockMessage(gt, host.resolution) ?? gt("Finding your default machine…"));
    return (
      <ThreadScreenFallback>
        <AppBar title={gt("New thread")} onBack={goBack} sidebar={false} />
        <ScreenScrollView className="flex-1 bg-screen px-5">
          <MachineNotice
            message={message}
            catalog={host}
            onPick={(id) => {
              setFailed(null);
              setPicked(id);
            }}
            retry={failed ? () => setFailed(null) : host.failed ? host.retry : undefined}
          />
        </ScreenScrollView>
      </ThreadScreenFallback>
    );
  }
  return (
    <>
      {preparingBranch ? (
        <ThreadScreenFallback>
          <NativeStackScreenOptions options={{ title: gt("New thread") }} />
          <AppBar title={gt("New thread")} onBack={goBack} sidebar={false} />
          <NativeHeaderTopInset className="flex-1 items-center justify-center gap-3 bg-screen">
            <AppActivityIndicator size="small" />
            <Text className="text-sm text-foreground-muted">{gt("Switching branch…")}</Text>
          </NativeHeaderTopInset>
        </ThreadScreenFallback>
      ) : (
        <NewTaskDraftScreen
          flowKey={flowKey}
          primaryHost={host.primary}
          machineInitialized={automatic}
          initialProjectRef={automatic ? undefined : preparedProjectRef}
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
