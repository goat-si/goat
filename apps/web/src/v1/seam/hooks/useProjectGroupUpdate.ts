// Seam (lane F, G20 CommandPalette) for v1 apps/web/src/hooks/useProjectGroupUpdate.ts @916b5ccc1b2:
// Wires project pinning and group updates in CommandPalette and DraftHeroHeadline to GOAT 2's live `update_project` host command.
import { useLayoutEffect, useSyncExternalStore } from "react";
import { AuthOrchestrationOperateScope, type ProjectIconOverride } from "@goat2/contracts";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
  type AtomCommandResult,
} from "@goat2/client-runtime/state/runtime";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";

import { useOptionalHostClient } from "../../../host/HostProvider.tsx";
import { stackedThreadToast, toastManager } from "../../components/ui/toast";
import type { SidebarProjectGroupMember } from "../../sidebarProjectGrouping";
import { GOAT2_ENVIRONMENT_ID } from "../goat2/environment";
import { GOAT2_SCRATCH_PROJECT_ID } from "../goat2/newThreadDraft";
import { installTimelineHost } from "../goat2/timeline/hostItems.ts";
import { updateProjectOnHost } from "../state/projects";
import { readEnvironmentScope } from "../state/session";

export type ProjectGroupUpdate = Partial<{
  title: string;
  faviconPath: string | null;
  projectIcon: ProjectIconOverride | null;
  pinned: boolean;
  archived: boolean;
}>;

type ProjectGroupMember = Pick<
  SidebarProjectGroupMember,
  "environmentId" | "id" | "environmentLabel"
>;

type PinnableGroup = {
  readonly memberProjects: ReadonlyArray<ProjectGroupMember>;
  readonly pinned: boolean;
};

const NO_SUBSCRIBE = () => () => {};
const READ_FALSE = (): boolean => false;

function isRealGoat2Project(member: ProjectGroupMember): boolean {
  return member.environmentId === GOAT2_ENVIRONMENT_ID && member.id !== GOAT2_SCRATCH_PROJECT_ID;
}

/**
 * Writes one update to each member of a project group via GOAT 2's live `update_project` command,
 * reporting the first failure as a toast.
 */
export function useProjectGroupUpdate() {
  const client = useOptionalHostClient();
  const hostConnected = useSyncExternalStore(
    client ? client.subscribe : NO_SUBSCRIBE,
    client ? () => client.getSnapshot().connection === "open" : READ_FALSE,
    READ_FALSE,
  );

  // ratchet-allow react-effect-hooks -- bridges HostProvider client to non-hook projectEnvironment.update AtomCommand
  useLayoutEffect(() => (client ? installTimelineHost(client) : undefined), [client]);

  const updateProjectGroup = async <TMember extends ProjectGroupMember>(
    members: ReadonlyArray<TMember>,
    input: ProjectGroupUpdate | ((member: TMember) => ProjectGroupUpdate),
    failureTitle: string,
  ): Promise<AtomCommandResult<void, unknown>> => {
    const denied = checkProjectAccess(members, failureTitle);
    if (denied) return denied;
    if (client === null || client.getSnapshot().connection !== "open") {
      return failWith(failureTitle, "Not connected to GOAT host.");
    }
    for (const member of members) {
      if (!isRealGoat2Project(member)) {
        return failWith(failureTitle, "This project cannot be updated on this host.");
      }
      const revoked = checkProjectAccess([member], failureTitle);
      if (revoked) return revoked;
      const patch = typeof input === "function" ? input(member) : input;
      const result = await updateProjectOnHost(client, {
        projectId: member.id,
        ...patch,
      });
      if (result._tag === "Failure") {
        reportProjectFailure(
          members.length > 1
            ? `${failureTitle} on ${member.environmentLabel ?? "the current environment"}`
            : failureTitle,
          result,
        );
        return result;
      }
    }
    return AsyncResult.success(undefined);
  };

  const canOrganizeProjectGroup = (members: ReadonlyArray<ProjectGroupMember>): boolean =>
    members.length > 0 &&
    client !== null &&
    hostConnected &&
    members.every(isRealGoat2Project);

  return { updateProjectGroup, canOrganizeProjectGroup };
}

/** Pin state for a project group, shared by CommandPalette and DraftHeroHeadline. */
export function useProjectPin() {
  const { updateProjectGroup, canOrganizeProjectGroup } = useProjectGroupUpdate();

  const canPinProjectGroup = (group: PinnableGroup): boolean =>
    canOrganizeProjectGroup(group.memberProjects) &&
    group.memberProjects.every((member) =>
      readEnvironmentScope(member.environmentId, AuthOrchestrationOperateScope),
    );

  const setProjectGroupPinned = (group: PinnableGroup, pinned: boolean): void => {
    void updateProjectGroup(
      group.memberProjects,
      { pinned },
      pinned ? "Failed to pin project" : "Failed to unpin project",
    );
  };

  return {
    canPinProjectGroup,
    setProjectGroupPinned,
    toggleProjectGroupPin: (group: PinnableGroup) => setProjectGroupPinned(group, !group.pinned),
  };
}

/** Reports the first member this connection cannot change, and returns that failure. */
export function checkProjectAccess(
  members: ReadonlyArray<ProjectGroupMember>,
  failureTitle: string,
): AtomCommandResult<void, unknown> | null {
  const denied = members.find(
    (member) => !readEnvironmentScope(member.environmentId, AuthOrchestrationOperateScope),
  );
  return denied
    ? failWith(
        failureTitle,
        `This connection cannot change projects in ${denied.environmentLabel ?? "this environment"}.`,
      )
    : null;
}

export function reportProjectFailure(
  title: string,
  result: AtomCommandResult<unknown, unknown>,
): void {
  if (result._tag !== "Failure" || isAtomCommandInterrupted(result)) return;
  const error = squashAtomCommandFailure(result);
  toastManager.add(
    stackedThreadToast({
      type: "error",
      title,
      description: error instanceof Error ? error.message : "An error occurred.",
    }),
  );
}

function failWith(title: string, message: string): AtomCommandResult<void, unknown> {
  const result = AsyncResult.failure<void, Error>(Cause.fail(new Error(message)));
  reportProjectFailure(title, result);
  return result;
}
