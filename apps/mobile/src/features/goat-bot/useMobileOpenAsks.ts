import type { ChannelOpenAsk, EnvironmentId } from "@goat2/contracts";
import { RegistryContext, useAtomValue } from "@effect/atom-react";
import { Atom } from "effect/reactivity";
import { useContext, useEffect, useState } from "react";
import { environmentCatalog } from "../../connection/catalog";
import { useDisplayGeneration } from "../../persistence/pairedDisplayCache";
import { useDeadlinePassed } from "../../lib/clock";
import { getKeptSummaryPersistence, keptReadEpochAtom, staleAtom } from "./keptPerComputerStore";
import { KEPT_SUMMARY_TTL } from "./keptSummaryStore";

import { useAppActive } from "../../lib/appState";
import { useEnvironments } from "../../state/environments";
import { useEnvironmentQuery } from "../../state/query";
import { openAsks } from "./openAsksRead";
import { useComputerReadable, useKeptPerComputer } from "./useKeptPerComputer";

const noAccount = Atom.make<string | null>(null);
const noEpoch = Atom.make(0);
const noRestart = Atom.make<number | null>(null);
type Count = { readonly total: number; readonly truncated: boolean; readonly readAt: number };

/** Only a count crosses a disabled query. Question text and task links require a live answer. */
function useWaitingCount(id: EnvironmentId | null, live: Count | null, waiting: boolean) {
  const registry = useContext(RegistryContext);
  const persistence = getKeptSummaryPersistence(registry);
  const account = useAtomValue(persistence?.accountAtom ?? noAccount);
  const catalog = useAtomValue(environmentCatalog.catalogValueAtom);
  const entry = id === null ? undefined : catalog.entries.get(id);
  const generation = useDisplayGeneration(id ?? "");
  const readEpoch = useAtomValue(id === null ? noEpoch : keptReadEpochAtom(id));
  const epoch = generation + ":" + readEpoch;
  const stale = useAtomValue(id === null ? noRestart : staleAtom("asks", id));
  const readable = useComputerReadable(id);
  const allowed = readable && stale === null && entry?.enabled === true;
  const [held, setHeld] = useState<{
    id: typeof id; entry: typeof entry; account: typeof account; epoch: string; count: Count;
  } | null>(null);
  const count = allowed && held?.id === id && held.entry === entry &&
    held.account === account && held.epoch === epoch ? held.count : null;
  const expired = useDeadlinePassed(count === null ? null : count.readAt + KEPT_SUMMARY_TTL);
  if (allowed && live !== null && (count?.readAt !== live.readAt ||
    count.total !== live.total || count.truncated !== live.truncated))
    setHeld({ id, account, epoch, entry, count: live });
  else if (held !== null && (count === null || (!waiting && live === null))) setHeld(null);

  // oxlint-disable-next-line goat/react-effect-budget -- Resolve the same pairing lease as the offline roster during negotiation.
  useEffect(() => {
    if (!waiting || count !== null || !allowed || !persistence || id === null) return;
    let current = true;
    const lease = persistence.store.lease(id);
    void persistence.scopes(registry, id, false)
      .then((scopes) => persistence.store.restore(lease, "asks", scopes, Date.now()))
      .then((summary) => {
        if (!current || !summary || !persistence.store.isCurrent(lease)) return;
        const { total, truncated } = summary.data;
        setHeld({ id, entry, account, epoch, count: { total, truncated, readAt: summary.readAt } });
      })
      .catch(() => console.warn("Could not restore the waiting count."));
    return () => { current = false; };
  }, [account, allowed, count, entry, epoch, id, persistence, registry, waiting]);
  return waiting && !expired ? count : null;
}

export type MobileOpenAsks =
  /** A server before open asks: the roster keeps its per-bot badges and shows no strip. */
  | { readonly state: "unsupported" }
  | { readonly state: "loading" }
  | ({ readonly state: "cached" } & Count)
  | { readonly state: "failed"; readonly retry: () => void }
  /** The computer is offline and nothing was read from it before: what waits is unknown. */
  | { readonly state: "unavailable"; readonly computer: string }
  | {
      readonly state: "ready";
      readonly asks: ReadonlyArray<ChannelOpenAsk>;
      readonly total: number;
      /** The server read part of the waiting work; `total` is a lower bound. */
      readonly truncated: boolean;
      /** The last refresh failed; these asks are from an earlier read and may be out of date. */
      readonly staleRetry: (() => void) | null;
    };

/**
 * Open asks close when answered, not when a chat is visited. Read again whenever the roster comes
 * into view with the app in front (no channel.subscribeTaskChanges on the client runtime yet). A
 * failed refresh keeps earlier asks marked out of date, or shows only the failure after an empty read.
 */
export function useMobileOpenAsks(
  environmentId: EnvironmentId | null,
  visible: boolean,
): MobileOpenAsks {
  const { presentationById } = useEnvironments();
  const presentation = environmentId === null ? undefined : presentationById.get(environmentId);
  const connected = presentation?.connection.phase === "connected";
  const supported =
    environmentId !== null &&
    presentation?.serverConfig?.environment.capabilities.goatBotOpenAsks === true;
  const asks = useEnvironmentQuery(
    supported && connected ? openAsks({ environmentId, input: {} }) : null,
  );
  // The offline roster reads the durable summary. Keep full asks only in the live query.
  const kept = useKeptPerComputer("asks", environmentId, asks, !connected, false);
  const inView = useAppActive() && visible;
  const refresh = asks.refresh;
  // oxlint-disable-next-line goat/react-effect-budget -- Read the open asks again each time the roster comes into view with the app in front.
  useEffect(() => {
    if (supported && connected && inView) refresh();
  }, [supported, connected, inView, refresh]);
  // Nothing read from a selected computer yet (a cold start offline) is unknown, not an older server.
  const unknown = presentation !== undefined && presentation.serverConfig == null;
  const count = useWaitingCount(
    environmentId,
    kept && asks.successResult
      ? { total: kept.total, truncated: kept.truncated, readAt: asks.successResult.timestamp }
      : null,
    inView && (unknown || supported) && asks.error === null && kept === null,
  );
  if (connected && count !== null) return { state: "cached", ...count };
  if (connected && unknown) return { state: "loading" };
  if (!supported && !unknown) return { state: "unsupported" };
  if (!connected)
    return { state: "unavailable", computer: presentation?.entry.target.label ?? "its computer" };
  // The kept answer is the live one while connected, and nothing once access is refused.
  const earlier = kept;
  const failed = asks.error !== null;
  if (failed && (earlier === null || (earlier.asks.length === 0 && earlier.total === 0)))
    return { state: "failed", retry: refresh };
  if (earlier !== null)
    return {
      state: "ready",
      asks: earlier.asks,
      total: earlier.total,
      truncated: earlier.truncated,
      staleRetry: failed ? refresh : null,
    };
  return { state: "loading" };
}
