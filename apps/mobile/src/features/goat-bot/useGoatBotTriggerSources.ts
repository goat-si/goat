import {
  resolveProviderSkillsForCwd,
  resolveProviderSlashCommandsForCwd,
  withBuiltInProviderSkills,
} from "@goat2/client-runtime/providerSkills";
import { dedupeProviderSkillsByName } from "@goat2/client/provider-skills";
import type { EnvironmentId } from "@goat2/contracts";
import { useMemo } from "react";

import { useEnvironmentServerConfig, useQuietThreadShells } from "../../state/entities";
import { useEnvironments } from "../../state/environments";
import type {
  GoatBotTriggerBot,
  GoatBotTriggerSources,
  GoatBotTriggerThread,
} from "./goatBotComposerTriggers";

/**
 * What the bot chat's box suggests: the skills and commands of the bot's model on its machine
 * (GOAT's built-in skills included), the threads on every connected machine, and the machines
 * themselves. Threads are read only while the box holds an `@`; null while the chat has no machine.
 */
export function useGoatBotTriggerSources(input: {
  readonly environmentId: EnvironmentId | null;
  /** The chat's own thread, which is never offered as a reference to itself. */
  readonly chatThreadId: string | null;
  readonly providerInstanceId: string | null;
  readonly text: string;
  /** Active bots offered first under `@`, memoized by caller so keystrokes stay allocation-free. */
  readonly bots?: ReadonlyArray<GoatBotTriggerBot> | undefined;
}): GoatBotTriggerSources | null {
  const { environmentId, chatThreadId, providerInstanceId, bots } = input;
  const config = useEnvironmentServerConfig(environmentId);
  const shells = useQuietThreadShells(environmentId !== null && input.text.includes("@"));
  const { environments } = useEnvironments();

  const provider = useMemo(() => {
    if (environmentId === null) return null;
    const providers = config?.providers ?? [];
    return providers.find((entry) => entry.instanceId === providerInstanceId) ?? null;
  }, [config?.providers, environmentId, providerInstanceId]);

  const skills = useMemo(() => {
    if (environmentId === null) return [];
    const providers = config?.providers ?? [];
    const capabilities = config?.environment.capabilities;
    return provider
      ? withBuiltInProviderSkills(
          resolveProviderSkillsForCwd(provider, null),
          provider,
          config?.settings,
          {
            builtInSkills: capabilities?.builtInSkills,
            devDisciplineSkill: capabilities?.devDisciplineSkill,
          },
        )
      : dedupeProviderSkillsByName(providers.flatMap((entry) => entry.skills));
  }, [config?.environment.capabilities, config?.providers, config?.settings, environmentId, provider]);

  const providerCommands = useMemo(
    () => (environmentId !== null && provider ? resolveProviderSlashCommandsForCwd(provider, null) : []),
    [environmentId, provider],
  );

  const machines = useMemo(
    () =>
      environmentId === null
        ? []
        : environments.map((entry) => ({
            environmentId: entry.environmentId,
            label: entry.label,
          })),
    [environmentId, environments],
  );

  const threads = useMemo((): ReadonlyArray<GoatBotTriggerThread> => {
    if (environmentId === null || shells.length === 0) return [];
    const labels = new Map(environments.map((entry) => [entry.environmentId, entry.label]));
    const items: Array<GoatBotTriggerThread & { readonly updatedAtMs: number }> = [];
    for (const shell of shells) {
      if (shell.archivedAt !== null) continue;
      if (shell.deletedAt !== null && shell.deletedAt !== undefined) continue;
      if (shell.lineage.relationshipToParent === "subagent") continue;
      if (shell.environmentId === environmentId && String(shell.id) === chatThreadId) {
        continue;
      }
      const remoteMachineName = shell.source?.remoteMachine?.name?.trim() || null;
      items.push({
        environmentId: shell.environmentId,
        threadId: shell.id,
        title: shell.title,
        updatedAt: shell.updatedAt,
        updatedAtMs: Date.parse(shell.updatedAt) || 0,
        machine:
          remoteMachineName !== null
            ? remoteMachineName
            : shell.environmentId === environmentId
              ? null
              : (labels.get(shell.environmentId) ?? String(shell.environmentId)),
      });
    }
    items.sort((left, right) => right.updatedAtMs - left.updatedAtMs);
    return items;
  }, [chatThreadId, environmentId, environments, shells]);

  return useMemo(() => {
    if (environmentId === null) return null;
    return {
      skills,
      providerCommands,
      machines,
      threads,
      threadsSortedByRecency: true,
      ...(bots !== undefined && bots.length > 0 ? { bots } : {}),
    };
  }, [bots, environmentId, machines, providerCommands, skills, threads]);
}
