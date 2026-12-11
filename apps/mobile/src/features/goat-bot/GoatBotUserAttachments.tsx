import type { GoatBotAttachmentLabel } from "@goat2/client-runtime/goatBot";
import {
  ChatAttachmentId,
  type ChatFileAttachment,
  type EnvironmentId,
} from "@goat2/contracts";
import { mediaMimeTypeFromExtension } from "@goat2/client/media-preview";
import { Text, View, type TextStyle } from "react-native";

import { FilePreviewGallery } from "../../components/FilePreviewGallery";
import {
  FilePreviewModal,
  type FilePreviewItem,
  type FilePreviewSource,
} from "../../components/FilePreviewModal";
import { MessageAttachmentImage } from "../threads/MessageAttachmentImage";
import { ThreadMediaVisibleContext } from "../threads/threadMediaVisibleContext";
import { UserMessageVideo } from "../threads/UserMessageVideo";

const NOOP = () => {};

function attachmentMimeType(file: GoatBotAttachmentLabel): string {
  const dot = file.name.lastIndexOf(".");
  if (dot >= 0) {
    const detected = mediaMimeTypeFromExtension(file.name.slice(dot));
    if (detected !== null) return detected;
  }
  return file.type === "image" ? "image/png" : "application/octet-stream";
}

function isBotImageAttachment(file: GoatBotAttachmentLabel): boolean {
  return file.type === "image" || attachmentMimeType(file).toLowerCase().startsWith("image/");
}

function isBotVideoAttachment(file: GoatBotAttachmentLabel): boolean {
  if (isBotImageAttachment(file)) return false;
  return attachmentMimeType(file).toLowerCase().startsWith("video/");
}

/**
 * Renders sent user attachments inside a GOAT Bot message bubble: real image thumbnails (with
 * swipeable gallery preview), inline video players, and compact file labels for non-media files.
 */
export function GoatBotUserAttachments(props: {
  readonly environmentId: EnvironmentId | null;
  readonly messageId: string;
  readonly attachments: ReadonlyArray<GoatBotAttachmentLabel>;
  readonly bodyTextStyle: TextStyle;
  readonly onPressPreview?: ((source: FilePreviewSource) => void) | undefined;
}) {
  const { environmentId, messageId, attachments, bodyTextStyle, onPressPreview } = props;
  if (attachments.length === 0) return null;

  if (environmentId === null || onPressPreview === undefined) {
    return (
      <>
        {attachments.map((file) => (
          <Text
            key={file.id}
            numberOfLines={1}
            className="text-goat-person-message-foreground"
            style={{ opacity: 0.85, ...bodyTextStyle }}
          >
            {(isBotImageAttachment(file) ? "Photo · " : isBotVideoAttachment(file) ? "Video · " : "File · ") +
              file.name}
          </Text>
        ))}
      </>
    );
  }

  const images = attachments.filter(isBotImageAttachment);
  const videos = attachments.filter(isBotVideoAttachment);
  const files = attachments.filter((file) => !isBotImageAttachment(file) && !isBotVideoAttachment(file));

  const galleryItems: ReadonlyArray<FilePreviewItem> = images.map((file) => {
    const mimeType = attachmentMimeType(file);
    const resource = {
      _tag: "attachment" as const,
      attachmentId: file.id,
      fileName: file.name,
      mimeType,
    };
    return {
      kind: "image",
      environmentId,
      resource,
      name: file.name,
      actionsSource: {
        name: file.name,
        mimeType,
        environmentId,
        resource,
      },
    };
  });

  return (
    <View className="gap-1.5">
      {images.length > 0 ? (
        <ThreadMediaVisibleContext value={true}>
          <FilePreviewGallery value={galleryItems}>
            <View className="flex-row flex-wrap gap-1.5">
              {images.map((file) => (
                <MessageAttachmentImage
                  key={file.id}
                  environmentId={environmentId}
                  attachmentId={file.id}
                  name={file.name}
                  mimeType={attachmentMimeType(file)}
                  className={
                    images.length === 1
                      ? "h-40 w-44 rounded-[14px] bg-goat-person-message-foreground/15"
                      : "h-24 w-24 rounded-[12px] bg-goat-person-message-foreground/15"
                  }
                  onPressPreview={onPressPreview}
                />
              ))}
            </View>
          </FilePreviewGallery>
        </ThreadMediaVisibleContext>
      ) : null}
      {videos.map((file, index) => {
        const uploaded: ChatFileAttachment = {
          type: "file",
          id: ChatAttachmentId.make(file.id),
          name: file.name,
          mimeType: attachmentMimeType(file),
          sizeBytes: 1,
        };
        return (
          <View key={file.id} style={{ width: 220 }}>
            <UserMessageVideo
              environmentId={environmentId}
              messageId={messageId}
              index={index}
              local={null}
              uploaded={uploaded}
              onPlaybackStart={NOOP}
            />
          </View>
        );
      })}
      {files.map((file) => (
        <Text
          key={file.id}
          numberOfLines={1}
          className="text-goat-person-message-foreground"
          style={{ opacity: 0.85, ...bodyTextStyle }}
        >
          {`File · ${file.name}`}
        </Text>
      ))}
    </View>
  );
}

export function GoatBotMediaPreviewModal(props: {
  readonly source: FilePreviewSource | null;
  readonly onRequestClose: () => void;
}) {
  return <FilePreviewModal source={props.source} onRequestClose={props.onRequestClose} />;
}
