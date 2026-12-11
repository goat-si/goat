import { useAtomMount } from "@effect/atom-react";
import { Atom } from "effect/reactivity";
import { useMemo } from "react";
import { providerWorkspaceSnapshotRefresh } from "../../state/provider-workspace-snapshot-refresh";
import { resolveThreadProviderSkills } from "@goat2/client-runtime/providerSkills";
import type { ThreadDetailScreenProps } from "./ThreadDetailScreenProps";
import { threadWorkspaceCwd } from "./threadWorkspaceCwd";

type TranscriptSkillsInput = Pick<
  ThreadDetailScreenProps,
  | "environmentId"
  | "connectionStateLabel"
  | "showContent"
  | "threadCwd"
  | "projectWorkspaceRoot"
  | "draftMode"
> & {
  readonly serverConfig: Parameters<typeof resolveThreadProviderSkills>[0];
  readonly selectedThread: {
    readonly modelSelection: Pick<
      ThreadDetailScreenProps["selectedThread"]["modelSelection"],
      "instanceId"
    >;
    readonly projectId: ThreadDetailScreenProps["selectedThread"]["projectId"];
  };
};

const idleTranscriptRefresh = Atom.make(undefined);

export function useThreadTranscriptSkills(input: TranscriptSkillsInput, withoutComposer: boolean) {
  const { environmentId, selectedThread, serverConfig } = input;
  const { instanceId } = selectedThread.modelSelection;
  const { projectId } = selectedThread;
  const cwd = threadWorkspaceCwd({
    threadCwd: input.threadCwd,
    projectWorkspaceRoot: input.projectWorkspaceRoot,
    isDraft: input.draftMode !== undefined,
  });
  useAtomMount(
    withoutComposer &&
      input.showContent !== false &&
      input.connectionStateLabel === "connected" &&
      cwd &&
      serverConfig?.providers.some((provider) => provider.instanceId === instanceId)
      ? providerWorkspaceSnapshotRefresh({ environmentId, instanceId, cwd })
      : idleTranscriptRefresh,
  );
  return useMemo(
    () => resolveThreadProviderSkills(serverConfig, instanceId, cwd, projectId),
    [serverConfig, instanceId, cwd, projectId],
  );
}
