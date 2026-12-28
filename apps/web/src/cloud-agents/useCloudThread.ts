// One open cloud session: what is known about it, what can be done with it, and the steps. Opening it reads this machine's own record.
// Only a step that a person presses can start a machine.
import { useState, useSyncExternalStore } from "react";
import type { CloudAgentControl, CloudAgentSessionState } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { cloudSessionKey, type CloudSessionRef } from "../ui-state/uiState.ts";
import { controlCloudSession, readCloudSession, type CloudAnswer, type CloudFailure } from "./cloudAgentClient.ts";
import { canCheck, cloudSteps } from "./cloudLifecycle.ts";
import { loadCloudAccounts, useCloudAccounts } from "./cloudOverviews.ts";
import { cloudProviderMeta, knownCloudProvider } from "./cloudProviders.ts";
import { useCloudRead } from "./cloudReads.ts";
import { keepCloudSession, readCloudSessions, subscribeCloudSessions } from "./cloudSessions.ts";
import { capabilitiesOf, findAccount } from "./cloudTargets.ts";
import { visitCloudSession } from "./cloudMarks.ts";
import { useCloudTimeline } from "./cloudTimelines.ts";

const findRow = (client: HostClient, ref: CloudSessionRef) =>
  readCloudSessions(client).find((entry) => entry.session.id === ref.id && (entry.machine?.nodeId ?? null) === (ref.machine?.nodeId ?? null));

/** What shows is read: when it opens, when its work ends, and when the person comes back to the window. */
function followShown(client: HostClient, ref: CloudSessionRef, listener: () => void): () => void {
  let read: string | null = null;
  const look = () => {
    const session = findRow(client, ref)?.session;
    const shown = session && session.lifecycle + (session.completedAt ?? "");
    if (shown === undefined || shown === read || document.visibilityState !== "visible") return;
    read = shown;
    visitCloudSession(cloudSessionKey(ref));
  };
  look();
  document.addEventListener("visibilitychange", look);
  const stop = subscribeCloudSessions(client, () => { look(); listener(); });
  return () => { document.removeEventListener("visibilitychange", look); stop(); };
}

export function useCloudThread(client: HostClient, ref: CloudSessionRef) {
  const { id } = ref;
  const key = cloudSessionKey(ref);
  const accounts = useCloudAccounts(client);
  const [subscribe] = useState(() => (listener: () => void) => followShown(client, ref, listener));
  const row = useSyncExternalStore(subscribe, () => findRow(client, ref));
  const session = row?.session ?? null;
  // A place that came from a row's key has only the id of the machine.
  const machine = row?.machine ?? ref.machine;
  const timeline = useCloudTimeline(client, key);
  const [busy, setBusy] = useState<string | null>(null);
  // undefined: nothing was pressed yet, so a first read that failed shows.
  const [pressed, setPressed] = useState<CloudFailure | null | undefined>(undefined);
  // No refresh: no provider is asked and nothing wakes.
  const opened = useCloudRead(client, "session:" + key, async () => {
    const [answer] = await Promise.all([readCloudSession(client, id, machine, false), loadCloudAccounts(client, machine)]);
    if (answer.ok) keepCloudSession(client, machine, answer.value);
    return answer;
  });
  const failure = pressed !== undefined ? pressed : opened.done && opened.value && !opened.value.ok ? opened.value : null;
  const work = async (name: string, step: () => Promise<CloudAnswer<CloudAgentSessionState>>): Promise<boolean> => {
    setBusy(name);
    setPressed(null);
    const answer = await step();
    setBusy(null);
    if (answer.ok) keepCloudSession(client, machine, answer.value);
    else setPressed(answer);
    return answer.ok;
  };
  const provider = cloudProviderMeta(session?.providerId ?? "");
  const known = knownCloudProvider(session?.providerId ?? "");
  const target = session && known ? { providerId: known, providerInstanceId: session.providerInstanceId, machine } : null;
  const can = target ? capabilitiesOf(accounts, target) : null;
  const { steps, message } = session ? cloudSteps(session, can) : { steps: [], message: null };
  return {
    key, machine, session, timeline, failure, busy, provider, can, steps, message,
    opening: !opened.done,
    account: (target ? findAccount(accounts, target)?.account : undefined) ?? session?.providerInstanceId ?? "",
    // A provider can sleep in other states too. Its refusal says so, and only a person sends again.
    wakes: message === "wake" || (message !== null && failure?.reason === "would_wake"),
    checks: session !== null && canCheck(session, can),
    act: (control: CloudAgentControl) => work(control.kind, () => controlCloudSession(client, id, control, machine)),
    check: () => void work("check", () => readCloudSession(client, id, machine, true)),
  };
}
export type CloudThreadState = ReturnType<typeof useCloudThread>;
export type OpenCloudThread = CloudThreadState & { readonly session: CloudAgentSessionState };
