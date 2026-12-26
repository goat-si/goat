import { createKeptStore, keptPlace, type KeptStore } from "../ui-state/keptText.ts";
import type { ForgePort } from "./forgePort.ts";

export type DiscussionSnapshot = {
  readonly pending: boolean;
  readonly uncertain: boolean;
  readonly message: string | null;
  readonly unavailable: ReadonlyArray<string>;
  readonly drafts: Readonly<Record<string, string>>;
};
type Drafts = DiscussionSnapshot["drafts"];
type DiscussionStatus = Omit<DiscussionSnapshot, "drafts">;
const NO_STATUS: DiscussionStatus = { pending: false, uncertain: false, message: null, unavailable: [] };
const NO_DRAFTS: Drafts = {};
const EMPTY: DiscussionSnapshot = { ...NO_STATUS, drafts: NO_DRAFTS };

/** Per session: what the actions of one port are doing, and the drafts of a port that has no kept store. */
interface PortState {
  readonly status: KeptStore<DiscussionStatus>;
  readonly ownDrafts: KeptStore<unknown>;
  readonly snapshots: Map<string, { readonly status: DiscussionStatus | undefined; readonly drafts: Drafts | undefined; readonly snapshot: DiscussionSnapshot }>;
}
const states = new WeakMap<ForgePort, PortState>();
const draftsPlace = (key: string) => keptPlace("pr-discussion", key);

/** The drafts wait in `kept` (the owner's store), so they outlive this port; the state of its actions ends with it. */
export function discussionStore(port: ForgePort, kept?: KeptStore<unknown>) {
  let state = states.get(port);
  if (!state) { state = { status: createKeptStore(), ownDrafts: createKeptStore(), snapshots: new Map() }; states.set(port, state); }
  const { status, ownDrafts, snapshots } = state;
  const drafts = kept ?? ownDrafts;
  const get = (key: string): DiscussionSnapshot => {
    const nowStatus = status.get(key);
    const nowDrafts = drafts.get(draftsPlace(key)) as Drafts | undefined;
    if (!nowStatus && !nowDrafts) return EMPTY;
    const last = snapshots.get(key);
    if (last && last.status === nowStatus && last.drafts === nowDrafts) return last.snapshot;
    const snapshot = { ...(nowStatus ?? NO_STATUS), drafts: nowDrafts ?? NO_DRAFTS };
    snapshots.set(key, { status: nowStatus, drafts: nowDrafts, snapshot });
    return snapshot;
  };
  return {
    get,
    subscribe: (listener: () => void) => {
      const stops = [status.subscribe(listener), drafts.subscribe(listener)];
      return () => { for (const stop of stops) stop(); };
    },
    update: (key: string, change: (current: DiscussionSnapshot) => DiscussionSnapshot) => {
      const current = get(key);
      const { drafts: nextDrafts, ...next } = change(current);
      if (nextDrafts !== current.drafts) drafts.update(draftsPlace(key), () => (Object.keys(nextDrafts).length > 0 ? nextDrafts : undefined));
      if (next.pending !== current.pending || next.uncertain !== current.uncertain || next.message !== current.message || next.unavailable !== current.unavailable) {
        status.update(key, () => (next.pending || next.uncertain || next.message || next.unavailable.length > 0 ? next : undefined));
      }
    },
  };
}

export function withoutSubmittedDraft(snapshot: DiscussionSnapshot, key: string, submitted: string | undefined): DiscussionSnapshot {
  if (submitted === undefined || snapshot.drafts[key] !== submitted) return snapshot;
  const drafts = { ...snapshot.drafts }; delete drafts[key];
  return { ...snapshot, drafts };
}
