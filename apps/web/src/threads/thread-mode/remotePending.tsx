import { useLatestRef } from "../../lib/useLatest.ts";
// The pending view of a thread on another machine whose card has not arrived (split from ThreadMode.tsx).
import { findLocalFleetMachine } from "../../fleet/localMachine.ts";
import { useFleetFeed } from "../../fleet/useFleetFeed.ts";
import { forgetInferredThreadKey } from "../inferredThreadKeys.ts";
import { useEffect, useState } from "react";
import { useClient, useMachineInterest, useMachineOpenState } from "../../host/HostProvider.tsx";
import { threadKey } from "../../host/threadIdentity.ts";
import type { FleetSnapshot, MachineRef, ThreadLocation } from "@goat2/contracts-rs";
import { useWebLocale, webT } from "../../i18n/index.ts";

const REMOTE_CARD_WAIT_MS = 10_000;
/** The most machines a locate_thread answer lists as unreachable (goat2-host-ws locate_thread.rs MAX_PEERS). */
const LOCATE_UNREACHABLE_CAP = 16;

/**
 * Whether some machines that did not answer are left out of `unreachable`: the host counts them in
 * `unreachableOmitted`; an older host lists at most 16 and says nothing, so a full list may hide more.
 */
function locateLeftMachinesOut(location: ThreadLocation): boolean {
  return (location.unreachableOmitted ?? 0) > 0 || (location.unreachable?.length ?? 0) >= LOCATE_UNREACHABLE_CAP;
}

/**
 * Where a RemoteThreadPending view for `<pending machine>:<id>` opens instead, from its own locate_thread answer
 * (follow-up of #4464). Two machines can hold copies of one id (review round 1 P1), so a key moves only when nothing
 * named its machine and the answer points elsewhere:
 * - `remote` naming another machine, for a key this app guessed (`inferred`: a child id opened from a thread on that
 *   machine, inferredThreadKeys.ts). A scoped link or a row named the machine and stays: the host may answer from a
 *   lookup cached before that machine joined (locate_thread.rs Cache, review round 2 P1). Even a guess moves only when
 *   this host's fleet lists the pending machine, it is not unreachable and the unreachable list is under its cap of 16
 *   (locate_thread.rs locate asks every fleet machine and lists the ones that did not answer).
 * - `local`: the host answers it from its own store without asking any other machine, so it proves nothing about the
 *   pending machine unless that machine is this one (a scoped link to this machine pasted here).
 * Null otherwise (the pending machine itself, several machines, none, or no proof): the view stays.
 */
export function remotePendingRedirectKey(location: ThreadLocation, threadId: string, pendingNodeId: string, fleet: FleetSnapshot | null, inferred: boolean): string | null {
  if (location.outcome === "local") return findLocalFleetMachine(fleet)?.status.machine.nodeId === pendingNodeId ? threadId : null;
  if (!inferred || location.outcome !== "remote" || !location.machine || location.machine.nodeId === pendingNodeId) return null;
  const unreachable = location.unreachable ?? [];
  const asked = fleet?.machines.some((entry) => entry.status.machine.nodeId === pendingNodeId) === true;
  if (!asked || locateLeftMachinesOut(location) || unreachable.some((entry) => entry.nodeId === pendingNodeId)) return null;
  return threadKey(threadId, location.machine);
}

/**
 * A thread on another machine whose card this app does not hold yet (a child or a link of a thread on that machine):
 * the machine is linked while this shows so the card can arrive, and an unreachable machine says so, never the
 * new-thread hero (owner bug 2026-12-04; wording as TurnThreadCards' remote card). A key naming this machine itself
 * opens the thread here at once, and a guessed key (`inferred`) whose answer shows the thread runs on another machine
 * opens it there (remotePendingRedirectKey, onRedirect) instead of waiting on this one.
 */
export function RemoteThreadPending({ machine, threadId, settled, inferred, onRedirect }: { machine: MachineRef; threadId: string; settled: boolean; inferred: boolean; onRedirect: (key: string) => void }) {
  useMachineInterest(machine, "focus", { open: true });
  const client = useClient();
  const open = useMachineOpenState(machine.nodeId);
  // The latest handler, fleet and guess, read when the answer arrives: a new closure or fleet frame never asks again.
  const redirectRef = useLatestRef(onRedirect);
  const fleet = useFleetFeed().snapshot;
  const fleetRef = useLatestRef(fleet);
  const inferredRef = useLatestRef(inferred);
  const isThisMachine = findLocalFleetMachine(fleet)?.status.machine.nodeId === machine.nodeId;
  // The guess is spent with this view: the same key opened later by a link or Back stays on its machine.
  const pendingNodeId = machine.nodeId;
  // oxlint-disable-next-line goat/react-effect-budget -- forgets this view's guessed key when the view closes
  useEffect(() => () => forgetInferredThreadKey(threadKey(threadId, { nodeId: pendingNodeId })), [threadId, pendingNodeId]);
  const name = machine.name.trim() || machine.nodeId;
  // Once the machine is linked and this app's cards are settled the card may still be missing: it can be older than
  // the hot cards this host keeps per machine (goat2-mesh MAX_HOT_CARDS). Asking the host where it is (locate_thread)
  // pins that card on this host, so the machine's cards are replayed with it (review round 2 P1, cold cards).
  const linked = open.status === "open" && settled;
  const locale = useWebLocale();
  const [answer, setAnswer] = useState<"asking" | "there" | "missing" | "failed" | null>(null);
  const [waited, setWaited] = useState(false);
  // oxlint-disable-next-line goat/react-effect-budget -- one host lookup and one bounded timer per linked machine while the card is missing
  useEffect(() => {
    setWaited(false);
    setAnswer(null);
    if (isThisMachine) { redirectRef.current(threadId); return; }
    if (!linked) return;
    let live = true;
    setAnswer("asking");
    void client.locateThread(threadId).then((result) => {
      if (!live) return;
      if (!result.ok) { setAnswer("failed"); return; }
      const location = result.value;
      const redirect = remotePendingRedirectKey(location, threadId, machine.nodeId, fleetRef.current, inferredRef.current);
      if (redirect !== null) { redirectRef.current(redirect); return; }
      // The machine may be among those that did not answer even when it is not listed (left out past the cap).
      const unreachable = (location.unreachable ?? []).some((m) => m.nodeId === machine.nodeId) || locateLeftMachinesOut(location);
      setAnswer(location.outcome === "remote" && location.machine?.nodeId === machine.nodeId ? "there"
        : location.outcome === "not_found" && !unreachable ? "missing" : "failed");
    });
    const timer = setTimeout(() => setWaited(true), REMOTE_CARD_WAIT_MS);
    return () => { live = false; clearTimeout(timer); };
  }, [linked, client, threadId, machine.nodeId, isThisMachine]);
  const text = webT(open.status === "error"
    ? "thread.remotePending.unreachable"
    : answer === "missing"
      ? "thread.remotePending.missing"
      : linked && waited && answer !== "asking"
        ? "thread.remotePending.notReceived"
        : "thread.remotePending.opening", { name }, locale);
  return <div data-remote-thread-pending={machine.nodeId} role="status" style={{ alignItems: "center", color: "var(--goat2-faint, #8F8F8F)", display: "flex", flex: 1, fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12, justifyContent: "center", minHeight: 0 }}>{text}</div>;
}
