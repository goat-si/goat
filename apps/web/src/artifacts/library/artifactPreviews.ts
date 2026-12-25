// The readable beginning of the artifacts on screen (artifact_previews), asked for in one request per machine and kept
// for the newest few hundred versions. A version's text never changes, so nothing is read twice.
import { useState, useSyncExternalStore } from "react";
import type { ArtifactPreview, MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import { readArtifactPreviews } from "../api.ts";
import { machineKey } from "./libraryModel.ts";

const KEPT = 400;
const BATCH = 40;
/** Cards that scroll past faster than this are not asked for. */
const SETTLE_MS = 90;

/** null: asked, and the machine has none. */
type Known = ArtifactPreview | null;

class PreviewStore {
  private readonly known = new Map<string, Known>();
  private readonly wanted = new Map<string, { readonly machine: MachineRef | null; readonly versionId: string }>();
  private readonly watchers = new Map<string, Set<() => void>>();
  private timer: ReturnType<typeof setTimeout> | null = null;
  private readonly client: HostClient;
  constructor(client: HostClient) { this.client = client; }

  read(key: string): Known | undefined { return this.known.get(key); }

  watch(key: string, machine: MachineRef | null, versionId: string, changed: () => void): () => void {
    const set = this.watchers.get(key) ?? new Set();
    this.watchers.set(key, set);
    set.add(changed);
    if (!this.known.has(key)) {
      this.wanted.set(key, { machine, versionId });
      this.timer ??= setTimeout(() => { this.timer = null; this.ask(); }, SETTLE_MS);
    }
    return () => {
      set.delete(changed);
      if (set.size > 0) return;
      this.watchers.delete(key);
      this.wanted.delete(key);
    };
  }

  private ask(): void {
    const byMachine = Map.groupBy(this.wanted.values(), (one) => machineKey(one.machine));
    this.wanted.clear();
    for (const asked of byMachine.values()) {
      const machine = asked[0]?.machine ?? null;
      for (let i = 0; i < asked.length; i += BATCH) void this.readBatch(machine, asked.slice(i, i + BATCH).map((one) => one.versionId));
    }
  }

  private async readBatch(machine: MachineRef | null, versionIds: readonly string[]): Promise<void> {
    const answer = await readArtifactPreviews(this.client, machine, versionIds);
    // A failed read is asked again when the card is next on screen; until then it shows its kind.
    if (!answer.ok) return;
    const found = new Map(answer.value.previews.map((preview) => [preview.versionId, preview]));
    for (const versionId of versionIds) {
      const key = previewKey(machine, versionId);
      this.known.delete(key);
      this.known.set(key, found.get(versionId) ?? null);
      for (const changed of this.watchers.get(key) ?? []) changed();
    }
    for (const key of this.known.keys()) {
      if (this.known.size <= KEPT) break;
      if (!this.watchers.has(key)) this.known.delete(key);
    }
  }
}

function previewKey(machine: MachineRef | null, versionId: string): string {
  return machineKey(machine) + "\u0000" + versionId;
}

const stores = new WeakMap<HostClient, PreviewStore>();

function previewSource(client: HostClient, machine: MachineRef | null, versionId: string | null) {
  let store = stores.get(client);
  if (!store) stores.set(client, (store = new PreviewStore(client)));
  const from = store;
  const key = versionId === null ? "" : previewKey(machine, versionId);
  return {
    client, key,
    subscribe: (changed: () => void) => (versionId === null ? () => {} : from.watch(key, machine, versionId, changed)),
    read: () => from.read(key),
  };
}

/** The version's preview while the calling card is on screen: undefined while it is read, null when there is none. */
export function useArtifactPreview(client: HostClient, machine: MachineRef | null, versionId: string | null): Known | undefined {
  const [kept, setKept] = useState(() => previewSource(client, machine, versionId));
  let source = kept;
  if (source.client !== client || source.key !== (versionId === null ? "" : previewKey(machine, versionId))) {
    source = previewSource(client, machine, versionId);
    setKept(source);
  }
  return useSyncExternalStore(source.subscribe, source.read, source.read);
}
