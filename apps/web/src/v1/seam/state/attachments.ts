import type { AttachmentCreateUploadUrlInput, EnvironmentId } from "@goat/contracts";
import type { ComposerThreadTarget } from "../../composerDraftStore";
import { useComposerDraftStore } from "../../composerDraftStore";
import { appAtomRegistry } from "../../rpc/atomRegistry";
import { timelineHostAtom } from "../goat2/timeline/hostItems";
import { GOAT2_ENVIRONMENT_ID } from "../goat2/environment";
import type { HostClient } from "../../../host/client.ts";

// Switch on when lane E ships C5-36 unbound uploads for new-thread drafts.
export const ALLOW_UNBOUND_ATTACHMENT_UPLOADS: boolean = false;
const unavailableClients = new WeakSet<HostClient>();
const availabilityListeners = new Set<() => void>();
export const attachmentUploadAvailable = (client: HostClient) => !unavailableClients.has(client);
export function subscribeAttachmentUploadAvailability(listener: () => void) {
  availabilityListeners.add(listener);
  return () => { availabilityListeners.delete(listener); };
}

export const attachmentEnvironment = {
  async createUploadUrl(environmentId: EnvironmentId, target: ComposerThreadTarget | undefined, attachment: AttachmentCreateUploadUrlInput) {
    if (environmentId !== GOAT2_ENVIRONMENT_ID) throw new Error("Not connected");
    const threadId = typeof target === "string" ? useComposerDraftStore.getState().draftThreadsByThreadKey[target]?.threadId : target?.threadId;
    if (!threadId && !ALLOW_UNBOUND_ATTACHMENT_UPLOADS) throw new Error("Attachments can be added after the thread starts.");
    const client = appAtomRegistry.get(timelineHostAtom);
    if (!client) throw new Error("Not connected");
    if (!attachmentUploadAvailable(client)) throw new Error("Attachments are unavailable.");
    const request = attachment.type === "file" ? attachment : { ...attachment, type: "image" as const };
    const answer = await client.createAttachmentUploadUrl({ ...(threadId ? { threadId } : {}), attachment: request });
    if (!answer.ok) {
      if (answer.kind === "unavailable") {
        unavailableClients.add(client);
        for (const listener of availabilityListeners) listener();
      }
      throw new Error(answer.kind === "unavailable" ? "Attachments are unavailable." : answer.error?.message ?? "Upload could not start");
    }
    return answer.value;
  },
  async remove(): Promise<void> { throw new Error("Deleting pending attachments is unavailable."); },
};
