import { useAtomValue } from "@effect/atom-react";
import { scopeThreadRef } from "@goat2/client-runtime/environment";
import { threadKey } from "@goat2/client-runtime/state/entities";
import type { ChildThreadApproval } from "@goat2/client-runtime/state/thread-requests";
import {
  AuthOrchestrationReadScope,
  type ChannelTaskId,
  type EnvironmentId,
  type HubNodesSnapshot,
  type RuntimeRequestId,
  type ScopedThreadRef,
  type ThreadId,
} from "@goat2/contracts";
import { Atom } from "effect/reactivity";
import { useMemo, type ComponentType } from "react";

import { environmentPresentations } from "../../state/presentation";
import { serverEnvironment } from "../../state/server";
import { environmentSession, readEnvironmentScope, sessionHasScope } from "../../state/session";
import { environmentThreadDetails, environmentThreadShells } from "../../state/threads";
import type { WaitingWorker } from "../threads/ChildApprovalContext";
import { ChildThreadApprovals } from "../threads/ChildThreadApprovals";
import { goatBotComputerConnectedNow } from "./goatBotComputerLink";
import type { MobileTaskChips } from "./mobileBotTaskStatus";
import type { MobileTaskApprovalObservation } from "./useMobileBotTaskLookup";

export interface MobileBotApprovalProps {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly taskId: ChannelTaskId | undefined;
  readonly chips: MobileTaskChips;
  readonly taskObservation?: MobileTaskApprovalObservation | undefined;
  readonly onOpenThread: (thread: { environmentId: EnvironmentId; id: ThreadId }) => void;
}

export type MobileBotApprovalSlot = ComponentType<MobileBotApprovalProps>;

const MAX_APPROVAL_DETAILS = 4;
// The heading of an approval the bot's own conversation asked for, before its thread shell loads.
const OWN_THREAD_TITLE = "this chat";

function verifiedHostEnvironments(
  snapshot: HubNodesSnapshot,
): ReadonlyMap<string, EnvironmentId | null> {
  const hosts = new Map<string, EnvironmentId | null>();
  for (const node of snapshot.nodes) {
    for (const { target, status } of node.routes) {
      const host = target.kind === "linked" ? target.name : target.alias;
      const id = status === "online" ? node.environmentId : null;
      hosts.set(host, hosts.has(host) && hosts.get(host) !== id ? null : id);
    }
  }
  return hosts;
}

export default function MobileBotApprovals(props: MobileBotApprovalProps) {
  const { environmentId, threadId, taskId, chips, taskObservation } = props;
  const requests = useMemo(
    () =>
      Atom.make((get) => {
        const workers = new Map<string, WaitingWorker>();
        const detailReads = new Map<
          string,
          {
            thread: ScopedThreadRef;
            title: string;
            requests: Set<RuntimeRequestId> | null;
          }
        >();
        const canOpen = (id: EnvironmentId) =>
          get(environmentPresentations.presentationAtom(id))?.connection.phase === "connected" &&
          sessionHasScope(get(environmentSession.sessionStateAtom(id)), AuthOrchestrationReadScope);
        let hostEnvironments: ReadonlyMap<string, EnvironmentId | null> | null = null;
        const remoteEnvironment = (host: string) => {
          if (hostEnvironments === null) {
            const result = canOpen(environmentId)
              ? get(serverEnvironment.hubNodesLive({ environmentId, input: {} }))
              : null;
            hostEnvironments =
              result?._tag === "Success" &&
              !result.waiting &&
              result.value.hubEnvironmentId === environmentId
                ? verifiedHostEnvironments(result.value)
                : new Map();
          }
          return hostEnvironments.get(host) ?? null;
        };
        // Bot Home (no task chosen) also answers approvals the bot's own thread asked for, with or without tasks;
        // they show first, outside the cap on worker details, and replace any task's pointer at the same thread.
        const own =
          taskId === undefined && canOpen(environmentId)
            ? scopeThreadRef(environmentId, threadId)
            : null;
        const ownKey = own === null ? null : threadKey(own);
        for (const chip of taskObservation === undefined ? chips.values() : [taskObservation]) {
          if (taskId !== undefined && chip.taskId !== taskId) continue;
          const worker = chip.worker;
          for (const need of chip.observed?.needsYou ?? []) {
            if (need.kind !== "approval") continue;
            const request = need.approval;
            const host = request === undefined ? worker?.host : request.host;
            const id = request?.threadId ?? worker?.threadId;
            if (id === undefined) {
              const key = JSON.stringify([chip.taskId]);
              workers.set(key, { thread: null, title: chip.title, observationKey: key });
              continue;
            }
            const destination = request?.environmentId;
            const target =
              request === undefined
                ? (worker?.environmentId ?? environmentId)
                : host === undefined
                  ? environmentId
                  : destination !== undefined &&
                      ((host === worker?.host && destination === worker.environmentId) ||
                        remoteEnvironment(host) === destination)
                    ? destination
                    : null;
            const ref = target === null ? null : scopeThreadRef(target, id);
            const key =
              ref === null
                ? JSON.stringify([environmentId, host, destination, id])
                : threadKey(ref);
            let observed = workers.get(key);
            if (observed === undefined) {
              const thread = ref !== null && canOpen(ref.environmentId) ? ref : null;
              const shell =
                thread === null ? null : get(environmentThreadShells.threadShellAtom(thread));
              const title =
                shell?.title ??
                (target === worker?.environmentId && id === worker.threadId
                  ? chip.title
                  : host === undefined
                    ? id
                    : `${host} · ${id}`);
              observed =
                thread === null
                  ? { thread: null, title, observationKey: key }
                  : { thread, title, observationKey: key };
              workers.set(key, observed);
            }
            const { thread, title } = observed;
            if (thread === null || request === undefined) continue;
            const detail = detailReads.get(key) ?? {
              thread,
              title,
              requests: new Set<RuntimeRequestId>(),
            };
            detail.requests?.add(request.requestId);
            detailReads.set(key, detail);
          }
        }
        if (taskId === undefined) {
          const bot = scopeThreadRef(environmentId, threadId);
          for (const child of get(environmentThreadShells.childThreadInputsAtom(bot))) {
            if (!child.hasPendingApprovals) continue;
            const thread = scopeThreadRef(child.environmentId, child.id);
            const key = threadKey(thread);
            const readable = canOpen(thread.environmentId);
            if (!workers.has(key)) {
              workers.set(key, {
                thread: readable ? thread : null,
                title: child.title,
                observationKey: key,
              });
            }
            if (readable) detailReads.set(key, { thread, title: child.title, requests: null });
          }
        }
        if (ownKey !== null) {
          workers.delete(ownKey);
          detailReads.delete(ownKey);
        }
        const approvals: ChildThreadApproval[] = [];
        if (own !== null) {
          const title = get(environmentThreadShells.threadShellAtom(own))?.title || OWN_THREAD_TITLE;
          for (const approval of get(environmentThreadDetails.pendingRequestsAtom(own))
            ?.approvals ?? [])
            approvals.push({ thread: own, title, approval });
        }
        for (const { thread, title, requests } of [...detailReads.values()].slice(
          0,
          MAX_APPROVAL_DETAILS,
        )) {
          for (const approval of get(environmentThreadDetails.pendingRequestsAtom(thread))
            ?.approvals ?? []) {
            if (requests === null || requests.has(approval.requestId))
              approvals.push({ thread, title, approval });
          }
        }
        return { approvals, workers: [...workers.values()] };
      }),
    [environmentId, threadId, taskId, chips, taskObservation],
  );
  const { approvals, workers } = useAtomValue(requests);
  return (
    <ChildThreadApprovals
      approvals={approvals}
      workers={workers}
      onOpenWorker={({ environmentId, threadId }) => {
        if (
          goatBotComputerConnectedNow(environmentId) &&
          readEnvironmentScope(environmentId, AuthOrchestrationReadScope)
        )
          props.onOpenThread({ environmentId, id: threadId });
      }}
    />
  );
}
