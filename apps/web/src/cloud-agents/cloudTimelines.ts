// The conversations of the cloud sessions that were read here. Only the answer about one session has its conversation, so the list of
// sessions stays small and a new list never takes a conversation away.
import type { CloudAgentTimelineEntry, MachineRef } from "@goat2/contracts-rs";
import { cloudThreadKey } from "@goat2/client";
import { clientStore } from "./clientStore.ts";

type Timeline = ReadonlyArray<CloudAgentTimelineEntry>;
const NONE: ReadonlyMap<string, Timeline> = new Map();
const MAX_KEPT = 20;
const store = clientStore<ReadonlyMap<string, Timeline>>(NONE);

/** undefined: this host keeps no conversations. */
export function keepCloudTimeline(client: object, machine: MachineRef | null, id: string, timeline: Timeline | undefined): void {
  if (!timeline) return;
  const key = cloudThreadKey(machine?.nodeId ?? null, id);
  const others = [...store.read(client)].filter(([known]) => known !== key).slice(1 - MAX_KEPT);
  store.write(client, new Map([...others, [key, timeline]]));
}

export const useCloudTimeline = (client: object, key: string): Timeline | undefined => store.use(client).get(key);
