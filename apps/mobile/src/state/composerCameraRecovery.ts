import { takePendingComposerCameraPhoto } from "../lib/composerImages";
import {
  appendComposerDraftAttachments,
  ensureComposerDraftsLoaded,
  waitForComposerDraftsLoaded,
} from "./use-composer-drafts";

/**
 * Android can kill the app while its camera is in front; the shot then comes back to a new process.
 * Called once at start, this adds such a shot to the thread draft that opened the camera.
 */
export async function recoverPendingComposerCameraPhoto(): Promise<void> {
  try {
    const recovered = await takePendingComposerCameraPhoto();
    if (recovered === null) return;
    if (recovered.error !== null) {
      console.warn("[composer-camera] could not attach a recovered photo", recovered.error);
    }
    if (recovered.attachments.length === 0) return;
    ensureComposerDraftsLoaded();
    await waitForComposerDraftsLoaded();
    appendComposerDraftAttachments(recovered.target.draftKey, recovered.attachments, {
      appendReference: recovered.target.appendReference,
    });
  } catch (error) {
    console.warn("[composer-camera] could not recover a camera photo", error);
  }
}

