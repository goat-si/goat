import { type ChatFileAttachment, type ChatImageAttachment } from "../../types";
import type { ComposerContextRecord, KnownComposerContextRecord } from "@goat2/contracts";
import { asKnownContextRecord } from "~/lib/composerContextRecords";
import {
  CHAT_USER_MARKDOWN_REMARK_PLUGINS,
  remarkEnableOrderedListNumbers,
} from "~/lib/markdownPipeline.ts";
import { remarkLinkFileMentions } from "../../timeline/messageFileMentions";
import "../../i18n/groups/threadView.ts";
import { webT } from "../../i18n/index.ts";

// GOAT 2: a bare `@path` file mention links to the file like a composer-picked one (messageFileMentions.ts).
export const USER_MESSAGE_REMARK_PLUGINS = [
  ...CHAT_USER_MARKDOWN_REMARK_PLUGINS,
  remarkEnableOrderedListNumbers,
  remarkLinkFileMentions,
];

export function resolvePreviewAnnotationImage(input: {
  record: Extract<KnownComposerContextRecord, { kind: "preview-annotation" }>;
  recordsById: ReadonlyMap<string, ComposerContextRecord>;
  userImages: ReadonlyArray<ChatImageAttachment>;
  previewImages: ReadonlyArray<ChatImageAttachment>;
  annotationRecordIds: ReadonlyArray<string>;
}): ChatImageAttachment | null {
  const screenshotRecord = input.record.screenshotContextId
    ? asKnownContextRecord(input.recordsById.get(input.record.screenshotContextId))
    : undefined;
  return (
    (screenshotRecord?.kind === "image"
      ? input.userImages.find((image) => image.id === screenshotRecord.attachmentId)
      : undefined) ??
    input.previewImages.find(
      (image) => image.name === `preview-annotation-${input.record.annotationId}.png`,
    ) ??
    input.previewImages[input.annotationRecordIds.indexOf(input.record.contextId)] ??
    null
  );
}

export function userMessageFileLabel(file: Pick<ChatFileAttachment, "name" | "source">) {
  return file.source?._tag === "pasted-text" ? webT("threadView.pastedText") : file.name;
}
