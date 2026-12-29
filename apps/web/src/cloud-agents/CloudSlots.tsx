// Where the cloud surfaces join the app. Each slot is empty and loads nothing until host_status.cloudAgents says that this host has a
// cloud provider that works.
import type { ReactNode } from "react";
import { DeferredLoadFailedNotice } from "../DeferredLoadFailed.tsx";
import { deferredSurface } from "../deferredSurface.ts";
import { deferredOverlay } from "../deferredDialog.ts";
import type { HostClient } from "../host/client.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useCloudAgentsFlag } from "./cloudAgentsFlag.ts";
import type { CloudSessionRef } from "../ui-state/uiState.ts";
import { closeCloudHandoff, useOpenCloudHandoff, type HandoffRequest } from "./cloudHandoffState.ts";
import { useCloudDraft } from "./cloudDraftStore.ts";

const nothing = { failed: () => null } as const;
const Control = deferredSurface<{ readonly client: HostClient }>(() => import("./CloudControl.tsx").then((m) => m.CloudControl), nothing);
const ModelControl = deferredSurface<{ readonly client: HostClient; readonly label: string; readonly openRequestNonce: number }>(() => import("./CloudModelChip.tsx").then((m) => m.CloudModelChip), nothing);
const Handoff = deferredOverlay<{ readonly client: HostClient; readonly request: HandoffRequest }>(() => import("./CloudHandoffDialog.tsx").then((m) => m.CloudHandoffDialog), closeCloudHandoff);
const headerPart = { pending: () => null, failed: () => null } as const;
interface OpenSession { readonly client: HostClient; readonly sessionRef: CloudSessionRef }
export const CloudBreadcrumbSlot = deferredSurface<OpenSession>(() => import("./CloudThreadHeader.tsx").then((m) => m.CloudThreadBreadcrumb), headerPart);
export const CloudPageButtonSlot = deferredSurface<OpenSession>(() => import("./CloudThreadHeader.tsx").then((m) => m.CloudThreadPageButton), headerPart);
/** An open session in the main pane. A person asked for it, so a chunk that does not load says so. */
export const CloudThreadSlot = deferredSurface<OpenSession & { readonly onStartNew: () => void }>(() => import("./CloudThreadView.tsx").then((m) => m.CloudThreadView), { failed: ({ retry }) => <DeferredLoadFailedNotice retry={retry} /> });

/** The composer's second row: where the draft runs. */
export function CloudControlSlot() {
  const client = useOptionalHostClient();
  return useCloudAgentsFlag(client) && client ? <Control client={client} /> : null;
}

/** The composer's model control. A cloud start runs a model of the provider's cloud, so the local choice steps aside. */
export function CloudModelSlot({ newThread, label, openRequestNonce, children }: { readonly newThread: boolean; readonly label: string; readonly openRequestNonce: number; readonly children: ReactNode }) {
  const client = useOptionalHostClient();
  const { target } = useCloudDraft();
  return newThread && target && client ? <ModelControl client={client} label={label} openRequestNonce={openRequestNonce} /> : children;
}

export function CloudHandoffHost() {
  const open = useOpenCloudHandoff();
  return open ? <Handoff key={open.key} client={open.client} request={open.request} /> : null;
}
