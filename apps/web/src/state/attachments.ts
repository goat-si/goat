import type { AttachmentCreateUploadUrlInput, EnvironmentId } from "@goat2/contracts";
import type { ComposerThreadTarget } from "../composerDraftStore";
import { useComposerDraftStore } from "../composerDraftStore";
import { appAtomRegistry } from "../rpc/atomRegistry";
import { timelineHostAtom } from "../timeline/hostItems";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import type { HostClient } from "../host/client.ts";
import { HOSTED_HTTP_ORIGIN, hostedAssetHttp } from "../hosted/hostedHttp.ts";
import { webT } from "../i18n/index.ts";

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
    if (environmentId !== GOAT2_ENVIRONMENT_ID) throw new Error(webT("fleet.graph.connUnreachable"));
    const threadId = typeof target === "string" ? useComposerDraftStore.getState().draftThreadsByThreadKey[target]?.threadId : target?.threadId;
    // A new-thread draft mints without a thread (C5-36): its first send_input / start_thread binds the upload.
    const client = appAtomRegistry.get(timelineHostAtom);
    if (!client) throw new Error(webT("fleet.graph.connUnreachable"));
    if (!attachmentUploadAvailable(client)) throw new Error(webT("appError.attachmentsUnavailable"));
    const request = attachment.type === "file" ? attachment : { ...attachment, type: "image" as const };
    const answer = await client.createAttachmentUploadUrl({ ...(threadId ? { threadId } : {}), attachment: request });
    if (!answer.ok) {
      if (answer.kind === "unavailable") {
        unavailableClients.add(client);
        for (const listener of availabilityListeners) listener();
      }
      throw new Error(answer.kind === "unavailable" ? webT("appError.attachmentsUnavailable") : answer.error?.message ?? webT("appError.uploadStartFailed"));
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
        done: Promise.reject(new Error(webT("composer.uploadFailed"))),
        abort: () => {},
      };
    }
    const controller = new AbortController();
    let timedOut = false;
    let cancelled = false;
    let rejected: Error | null = null;
    const timer = setTimeout(() => {
      timedOut = true;
      controller.abort();
    }, HOSTED_UPLOAD_TIMEOUT_MS);
    const done = (async () => {
      try {
        // PenFetch accepts string / Uint8Array / ArrayBuffer, not raw File/Blob instances.
        const buffer = await input.file.arrayBuffer();
        if (controller.signal.aborted) {
          throw new Error(timedOut ? webT("appError.uploadTimeout") : webT("appError.uploadCancelled"));
        }
        input.onProgress(0.1);
        const response = await hosted.fetch(input.url, {
          method: "POST",
          headers: { "Content-Type": input.mimeType },
          body: new Uint8Array(buffer),
          signal: controller.signal,
        });
        if (!response.ok) {
          rejected = new Error(webT("appError.uploadRejected", { status: response.status }));
          throw rejected;
        }
        input.onProgress(1);
      } catch (error) {
        if (timedOut) throw new Error(webT("appError.uploadTimeout"));
        if (cancelled || controller.signal.aborted) throw new Error(webT("appError.uploadCancelled"));
        if (error === rejected) throw error;
        throw new Error(webT("composer.uploadFailed"));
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
