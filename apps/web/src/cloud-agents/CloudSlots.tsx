// Where the cloud surfaces join the app. Each slot is empty and loads nothing until host_status.cloudAgents says that this host has a
// cloud provider that works.
import type { ReactNode } from "react";
import { deferredSurface } from "../deferredSurface.ts";
import { deferredOverlay } from "../deferredDialog.ts";
import type { HostClient } from "../host/client.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useCloudAgentsFlag } from "./cloudAgentsFlag.ts";
import { openCloudDialog, useCloudDialog, type CloudDialog } from "./cloudDialogs.ts";
import { useCloudDraft } from "./cloudDraftStore.ts";

const nothing = { failed: () => null } as const;
const Control = deferredSurface<{ readonly client: HostClient }>(() => import("./CloudControl.tsx").then((m) => m.CloudControl), nothing);
const Phrase = deferredSurface<{ readonly client: HostClient }>(() => import("./CloudPhrase.tsx").then((m) => m.CloudPhrase), nothing);
const Section = deferredSurface<{ readonly client: HostClient }>(() => import("./CloudSessionsSection.tsx").then((m) => m.CloudSessionsSection), nothing);
const Dialog = deferredOverlay<{ readonly dialog: CloudDialog }>(() => import("./CloudDialogs.tsx").then((m) => m.CloudDialogs), () => openCloudDialog(null));

/** The composer's second row: where the draft runs. */
export function CloudControlSlot() {
  const client = useOptionalHostClient();
  return useCloudAgentsFlag(client) && client ? <Control client={client} /> : null;
}

/** The composer's model phrase. A cloud start runs a model of the provider's cloud, so the local choice steps aside. */
export function CloudPhraseSlot({ newThread, children }: { readonly newThread: boolean; readonly children: ReactNode }) {
  const client = useOptionalHostClient();
  const { target } = useCloudDraft();
  return newThread && target && client ? <Phrase client={client} /> : children;
}

/** The thread sidebar's Cloud section. */
export function CloudSessionsSlot({ client }: { readonly client: HostClient | null }) {
  return useCloudAgentsFlag(client) && client ? <Section client={client} /> : null;
}

export function CloudDialogHost() {
  const dialog = useCloudDialog();
  return dialog ? <Dialog dialog={dialog} /> : null;
}
