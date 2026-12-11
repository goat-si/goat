import type { DraftComposerAttachment } from "../../lib/composerImages";
import {
  captureComposerPhoto,
  convertPastedImagesToAttachments,
  discardPastedImages,
  pickComposerFiles,
  pickComposerMedia,
} from "../../lib/composerImages";
import { ComposerAttachmentStrip } from "../../components/ComposerAttachmentStrip";
import * as Dialog from "../../components/ui/Dialog";
import type { EnvironmentId } from "@goat2/contracts";
import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { releaseUnusedComposerAttachmentFiles } from "../../state/use-composer-drafts";
import { ComposerAttachmentButton } from "../threads/ComposerAttachmentButton";
import { showComposerCameraRefusal } from "../threads/composerCameraRefusal";

async function pickAttachments(
  kind: "media" | "files",
  existingCount: number,
  maxBytes: number | undefined,
) {
  const result =
    kind === "files"
      ? await pickComposerFiles({ existingCount, maxBytes })
      : await pickComposerMedia({ existingCount, maxVideoBytes: maxBytes });
  return { picked: "files" in result ? result.files : result.attachments, error: result.error };
}

/** Deletes the local copies of files taken off a GOAT Bot message before it was sent. */
export function releaseGoatBotAttachments(attachments: ReadonlyArray<DraftComposerAttachment>) {
  void releaseUnusedComposerAttachmentFiles(attachments).catch((error) =>
    console.warn("[goat-bot] could not release attachment files", error),
  );
}

/** Deletes the native editor's copies of images pasted where the message takes none. */
export function discardGoatBotPaste(uris: ReadonlyArray<string>) {
  void discardPastedImages(uris).catch((error) =>
    console.warn("[goat-bot] could not delete pasted images", error),
  );
}

/** What a pick of photos or files needs from the screen it adds to. */
export interface GoatBotAttachmentPickTarget {
  readonly existingCount: number;
  /** Files are offered only when the server takes them; null means photos only. */
  readonly maxUploadBytes: number | null;
  readonly getLifetime: () => AbortSignal | undefined;
  /**
   * Picked files, with the lifetime the pick started in. Returns why some were not added, if any,
   * which the pick then shows instead of a second alert.
   */
  readonly onPicked: (
    attachments: ReadonlyArray<DraftComposerAttachment>,
    lifetime: AbortSignal,
  ) => string | null | void;
  /** A pick has started (1) or finished, picked, failed or cancelled (-1). */
  readonly onIntake?: ((change: 1 | -1) => void) | undefined;
}

/**
 * Brings files into the GOAT Bot message being written: a pick or a paste. Files that arrive after
 * the chat stopped taking them are released, not added, and report no end to that chat.
 */
async function takeIn(
  target: GoatBotAttachmentPickTarget,
  failureTitle: string,
  read: (lifetime: AbortSignal) => Promise<{
    readonly picked: ReadonlyArray<DraftComposerAttachment>;
    readonly error: string | null | undefined;
  }>,
) {
  const signal = target.getLifetime();
  if (!signal || signal.aborted) return;
  // Until the files are read, a photo may still be converted: the box is not empty.
  target.onIntake?.(1);
  await read(signal)
    .then(
      ({ picked, error }) => {
        if (signal.aborted) {
          releaseGoatBotAttachments(picked);
          return;
        }
        const refused = picked.length > 0 ? target.onPicked(picked, signal) : null;
        const message = error ?? refused;
        if (message) Dialog.alert(failureTitle, message);
      },
      (cause: unknown) => {
        if (signal.aborted) return;
        Dialog.alert(failureTitle, cause instanceof Error ? cause.message : "Try again.");
      },
    )
    .finally(() => {
      if (!signal.aborted) target.onIntake?.(-1);
    });
}

/** Picks photos or files, or takes a photo, for the GOAT Bot message being written. */
export function goatBotAttachmentPick(target: GoatBotAttachmentPickTarget, gt: SafeGTFn) {
  return (kind: "media" | "files" | "camera") =>
    kind === "camera"
      ? takeIn(target, gt("Could not take photo"), async (lifetime) => {
          const result = await captureComposerPhoto({ existingCount: target.existingCount });
          // The chat the camera was opened from; a later chat's lifetime is not this one.
          if (result.refusal !== null && !lifetime.aborted) {
            showComposerCameraRefusal(gt, result.refusal);
          }
          return { picked: result.attachments, error: result.error };
        })
      : takeIn(target, "Could not attach file", () =>
      pickAttachments(kind, target.existingCount, target.maxUploadBytes ?? undefined),
    );
}

/**
 * Adds images pasted into the message box, fitted under the image limit as a coding thread's paste
 * is (convertPastedImagesToAttachments); the message's file limit applies as for a pick.
 */
export function goatBotAttachmentPaste(target: GoatBotAttachmentPickTarget) {
  return async (uris: ReadonlyArray<string>) => {
    if (uris.length === 0) return;
    // A chat that stopped taking files reads nothing; the pasted copies go.
    const lifetime = target.getLifetime();
    if (!lifetime || lifetime.aborted) {
      discardGoatBotPaste(uris);
      return;
    }
    await takeIn(target, "Could not paste images", async () => {
      const result = await convertPastedImagesToAttachments({ uris });
      return { picked: result.attachments, error: result.error };
    });
  };
}

/** Adds photos, a camera shot or files to the GOAT Bot message being written. */
export function GoatBotAttachButton(
  props: GoatBotAttachmentPickTarget & { readonly disabled: boolean },
) {
  const gt = useSafeGT();
  const pick = goatBotAttachmentPick(props, gt);
  return (
    <ComposerAttachmentButton
      disabled={props.disabled}
      supportsFiles={props.maxUploadBytes !== null}
      onPickMedia={() => pick("media")}
      onPickFiles={() => pick("files")}
      onTakePhoto={() => pick("camera")}
    />
  );
}

export function GoatBotAttachmentStrip(props: {
  readonly environmentId: EnvironmentId | null;
  readonly attachments: ReadonlyArray<DraftComposerAttachment>;
  readonly onRemove: (id: string) => void;
}) {
  return (
    <ComposerAttachmentStrip
      {...(props.environmentId === null ? {} : { environmentId: props.environmentId })}
      attachments={props.attachments}
      onRemove={props.onRemove}
    />
  );
}
