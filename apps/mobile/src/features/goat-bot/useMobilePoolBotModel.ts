import { squashAtomCommandFailure } from "@goat2/client-runtime/state/runtime";
import { DEFAULT_SERVER_SETTINGS, type BotId, type ServerProvider } from "@goat2/contracts";
import { useEffect, useMemo, useState } from "react";

import { useEnvironmentServerConfig } from "../../state/entities";
import { readMachineNewThreadOptionsCommand } from "../../state/machine-new-thread-options";
import { useAtomCommand } from "../../state/use-atom-command";
import { expectedOwner, routeStillLive } from "./mobilePoolOwner";
import type { useMobileGoatBotMember } from "./useMobileBotRoster";

type Roster = ReturnType<typeof useMobileGoatBotMember>;
type Catalog = {
  readonly owner: NonNullable<Roster["poolRoute"]>["owner"];
  readonly providers: readonly ServerProvider[];
  readonly problem?: string;
};

function catalogFailure(nodeId: string, error: unknown) {
  const reason = typeof error === "object" && error && "reason" in error ? error.reason : null;
  if (reason === "remote_outdated") return `Update GOAT on ${nodeId}`;
  if (reason === "remote_unreachable") return `${nodeId} is offline`;
  return `Could not load models from ${nodeId}`;
}

/** The two menus and their settings sheet share one catalog for the applied Hub reading. */
export function useMobilePoolBotModel(roster: Roster) {
  const { poolRoute, main } = roster;
  const route = poolRoute && poolRoute.environmentId !== poolRoute.owner.nodeId ? poolRoute : null;
  const owner = route?.owner;
  const environmentId = route?.environmentId ?? null;
  const transport = useEnvironmentServerConfig(environmentId);
  const read = useAtomCommand(readMachineNewThreadOptionsCommand, { reportFailure: false });
  const [catalog, setCatalog] = useState<Catalog | null>(null);
  useEffect(() => {
    if (!owner || !environmentId) return;
    let current = true;
    const { nodeId } = owner;
    void read({ environmentId, input: { machine: { nodeId, name: nodeId } } }).then(result => {
      if (!current) return;
      setCatalog(result._tag === "Success"
        ? { owner, providers: result.value.providers }
        : { owner, providers: [], problem: catalogFailure(nodeId, squashAtomCommandFailure(result)) });
    });
    return () => { current = false; };
  }, [environmentId, owner, read]);
  const answer = catalog?.owner === owner ? catalog : null;
  const selection = main?.defaultModelSelection ?? null;
  const config = useMemo(() => transport && ({
    ...transport,
    providers: answer?.providers ?? [],
    settings: { ...DEFAULT_SERVER_SETTINGS, goatBotModelSelection: selection },
  }), [transport, answer, selection]);
  if (!environmentId || !config || !owner) return undefined;
  const problem = !answer ? "Loading Hub models…"
    : answer.problem ?? (!answer.providers.length ? "No Hub models available" : !main ? "Waiting for Hub bots" : null);
  return {
    environmentId, config, problem,
    expectedPoolOwner: expectedOwner(owner),
    canSave: (botId: BotId) => !problem && !!route && routeStillLive(route, environmentId) &&
      roster.isRosterCurrent() && roster.listedBots.some(bot => bot.botId === botId),
  };
}

export type MobileBotModelRelay = ReturnType<typeof useMobilePoolBotModel>;
