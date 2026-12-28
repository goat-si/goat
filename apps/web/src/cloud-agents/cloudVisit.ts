// After a visit to the provider's page, coming back to the window asks again: the person may have fixed it there.
import type { HostClient } from "../host/client.ts";
import { readNewThreadDraft } from "../newThreadDraft.ts";
import { forgetCloudRefusals } from "./cloudAgentClient.ts";
import { checkCloudTarget } from "./cloudCheck.ts";
import { readCloudDraft } from "./cloudDraftStore.ts";
import type { CloudTarget } from "./cloudTargets.ts";
import { draftCheckout } from "./draftCheckout.ts";

let waiting: (() => void) | null = null;

export function askAfterVisit(client: HostClient, target: CloudTarget): void {
  if (waiting) window.removeEventListener("focus", waiting);
  const back = () => {
    waiting = null;
    const { providerId, providerInstanceId, machine } = target;
    void forgetCloudRefusals(client, { providerId, providerInstanceId }, machine).then(() => {
      // The draft may be on another account or folder by now. That one was asked about when it was picked.
      const checkout = draftCheckout(readNewThreadDraft());
      if (checkout && readCloudDraft().target === target) void checkCloudTarget(client, target, checkout);
    });
  };
  waiting = back;
  window.addEventListener("focus", back, { once: true });
}
