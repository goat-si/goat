// What goes along with the message, above its text: the chips apps attached and the uploaded files.
import type { ComponentProps } from "react";
import { DeferredAppChips } from "../goat-apps/deferredApps.ts";
import type { ComposerUploads } from "../useComposerAttachmentUploads.ts";
import { ComposerAttachmentStrip } from "./ComposerAttachmentStrip.tsx";
import { composerDraftKeyForThread } from "./composerDraftStore.ts";

export function ComposerMessageItems({ threadId, bot, uploads, videoInput, audioInput, showDeliveryHints }: {
  /** null: a new thread's composer, or a bot's. */
  readonly threadId: string | null;
  readonly bot: boolean;
  readonly uploads: ComposerUploads | null;
  readonly showDeliveryHints: boolean;
} & Pick<ComponentProps<typeof ComposerAttachmentStrip>, "videoInput" | "audioInput">) {
  // A collapsed paste is drawn as its own chip in the text.
  const files = uploads?.items.filter((item) => item.pasteChipId === undefined) ?? [];
  return (
    <>
      <DeferredAppChips draftKey={threadId === null && bot ? null : composerDraftKeyForThread(threadId)} />
      {uploads && files.length > 0 ? (
        <ComposerAttachmentStrip items={files} onRemove={uploads.remove} onRetry={uploads.retry}
          videoInput={videoInput} showVideoDeliveryHint={showDeliveryHints} audioInput={audioInput} showAudioDeliveryHint={showDeliveryHints} />
      ) : null}
    </>
  );
}
