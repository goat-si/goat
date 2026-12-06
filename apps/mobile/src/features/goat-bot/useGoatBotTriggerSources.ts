import {
  dedupeProviderSkillsByName,
  resolveProviderSkillsForCwd,
  resolveProviderSlashCommandsForCwd,
  withBuiltInProviderSkills,
} from "@goat/client-runtime/providerSkills";
import type { EnvironmentId } from "@goat/contracts";

import { useEnvironmentServerConfig, useQuietThreadShells } from "../../state/entities";
import { useEnvironments } from "../../state/environments";
import type { GoatBotTriggerSources } from "./goatBotComposerTriggers";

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
}): GoatBotTriggerSources | null {
  const config = useEnvironmentServerConfig(input.environmentId);
  const shells = useQuietThreadShells(input.environmentId !== null && input.text.includes("@"));
  const { environments } = useEnvironments();
  if (input.environmentId === null) return null;
  const providers = config?.providers ?? [];
  const provider =
    providers.find((entry) => entry.instanceId === input.providerInstanceId) ?? null;
  const capabilities = config?.environment.capabilities;
  const skills = provider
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
  const labels = new Map(environments.map((entry) => [entry.environmentId, entry.label]));
  return {
    skills,
    providerCommands: provider ? resolveProviderSlashCommandsForCwd(provider, null) : [],
    machines: environments.map((entry) => ({
      environmentId: entry.environmentId,
      label: entry.label,
    })),
    threads: shells.flatMap((shell) => {
      if (shell.archivedAt !== null) return [];
      if (shell.lineage.relationshipToParent === "subagent") return [];
      if (shell.environmentId === input.environmentId && String(shell.id) === input.chatThreadId) {
        return [];
      }
      return [
        {
          environmentId: shell.environmentId,
          threadId: shell.id,
          title: shell.title,
          updatedAt: shell.updatedAt,
          machine:
            shell.environmentId === input.environmentId
              ? null
              : (labels.get(shell.environmentId) ?? String(shell.environmentId)),
        },
      ];
    }),
  };
}
