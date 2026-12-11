import type { AttachmentCreateUploadUrlInput, EnvironmentId } from "@goat2/contracts";
import type { ComposerThreadTarget } from "../../composerDraftStore";
import { useComposerDraftStore } from "../../composerDraftStore";
import { appAtomRegistry } from "../../rpc/atomRegistry";
import { timelineHostAtom } from "../goat2/timeline/hostItems";
import { GOAT2_ENVIRONMENT_ID } from "../goat2/environment";
import type { HostClient } from "../../../host/client.ts";
import { HOSTED_HTTP_ORIGIN, hostedAssetHttp } from "../../../hosted/hostedHttp.ts";

const HOSTED_UPLOAD_TIMEOUT_MS = 5 * 60_000;
const HOSTED_ORIGIN_PREFIX = `${HOSTED_HTTP_ORIGIN}/`;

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
    // A new-thread draft mints without a thread (C5-36): its first send_input / start_thread binds the upload.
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
  uploadBytes(input: {
    readonly url: string;
    readonly file: File;
    readonly mimeType: string;
    readonly onProgress: (progress: number) => void;
  }): { readonly done: Promise<void>; readonly abort: () => void } | null {
    if (!input.url.startsWith(HOSTED_ORIGIN_PREFIX)) return null;
    const hosted = hostedAssetHttp();
    if (!hosted) {
      return {
        done: Promise.reject(new Error("Upload failed")),
        abort: () => {},
      };
    }
    const controller = new AbortController();
    let timedOut = false;
    let cancelled = false;
    const timer = setTimeout(() => {
      timedOut = true;
      controller.abort();
    }, HOSTED_UPLOAD_TIMEOUT_MS);
    const done = (async () => {
      try {
        // PenFetch accepts string / Uint8Array / ArrayBuffer, not raw File/Blob instances.
        const buffer = await input.file.arrayBuffer();
        if (controller.signal.aborted) {
          throw new Error(timedOut ? "Upload timed out" : "Upload cancelled");
        }
        input.onProgress(0.1);
        const response = await hosted.fetch(input.url, {
          method: "POST",
          headers: { "Content-Type": input.mimeType },
          body: new Uint8Array(buffer),
          signal: controller.signal,
        });
        if (!response.ok) {
          throw new Error(`Upload rejected (${response.status})`);
        }
        input.onProgress(1);
      } catch (error) {
        if (timedOut) throw new Error("Upload timed out");
        if (cancelled || controller.signal.aborted) throw new Error("Upload cancelled");
        if (error instanceof Error && error.message.startsWith("Upload rejected (")) throw error;
        throw new Error("Upload failed");
      } finally {
        clearTimeout(timer);
      }
    })();
    return {
      done,
      abort: () => {
        cancelled = true;
        clearTimeout(timer);
        controller.abort();
      },
    };
  },
  async remove(): Promise<void> { throw new Error("Deleting pending attachments is unavailable."); },
};
