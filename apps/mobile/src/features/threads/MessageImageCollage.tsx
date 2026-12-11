import type { ChatImageAttachment, EnvironmentId } from "@goat2/contracts";
import { StyleSheet, View } from "react-native";

import type { FilePreviewSource } from "../../components/FilePreviewModal";
import type { SentImageHandoff } from "../../lib/sentImageHandoff";
import { MessageAttachmentImage } from "./MessageAttachmentImage";

export interface MessageCollageImageItem {
  readonly attachment: ChatImageAttachment;
  readonly handoff?: SentImageHandoff | undefined;
}

export type CollageLayoutMode = "single" | "pair" | "triple" | "grid";

export function resolveCollageLayoutMode(count: number): CollageLayoutMode {
  if (count <= 1) return "single";
  if (count === 2) return "pair";
  if (count === 3) return "triple";
  return "grid";
}

export function partitionCollageGridRows<T>(items: ReadonlyArray<T>): ReadonlyArray<ReadonlyArray<T>> {
  const rows: Array<ReadonlyArray<T>> = [];
  for (let index = 0; index < items.length; index += 2) {
    rows.push(items.slice(index, index + 2));
  }
  return rows;
}

const HAIRLINE = StyleSheet.hairlineWidth;

/**
 * T3 Code-inspired hairline image collage for mobile chat bubbles:
 * - 1 image: lone bounded natural aspect ratio (0.6-2.0)
 * - 2 images: 2-up 192px side-by-side split
 * - 3 images: asymmetric 3:2 left tall tile + 2 stacked right tiles (192px)
 * - 4+ images: 2-column 96px rows (odd last spans full width)
 */
export function MessageImageCollage(props: {
  readonly environmentId: EnvironmentId;
  readonly images: ReadonlyArray<MessageCollageImageItem>;
  readonly tileBackgroundClassName: string;
  readonly onPressPreview: (source: FilePreviewSource) => void;
}) {
  if (props.images.length === 0) return null;
  const mode = resolveCollageLayoutMode(props.images.length);
  const cellClassName = `h-full w-full ${props.tileBackgroundClassName}`;

  if (mode === "single") {
    const first = props.images[0];
    if (!first) return null;
    return (
      <View className="w-full max-w-[320px] overflow-hidden rounded-[18px]">
        <MessageAttachmentImage
          environmentId={props.environmentId}
          attachmentId={first.attachment.id}
          name={first.attachment.name}
          mimeType={first.attachment.mimeType}
          handoff={first.handoff}
          naturalAspectRatio
          className={`w-full rounded-[18px] ${props.tileBackgroundClassName}`}
          onPressPreview={props.onPressPreview}
        />
      </View>
    );
  }

  if (mode === "pair") {
    return (
      <View
        className="w-full max-w-[320px] flex-row overflow-hidden rounded-[20px]"
        style={{ height: 192, gap: HAIRLINE }}
      >
        {props.images.map(({ attachment, handoff }) => (
          <View key={attachment.id} className="flex-1 overflow-hidden">
            <MessageAttachmentImage
              environmentId={props.environmentId}
              attachmentId={attachment.id}
              name={attachment.name}
              mimeType={attachment.mimeType}
              handoff={handoff}
              fill
              className={cellClassName}
              onPressPreview={props.onPressPreview}
            />
          </View>
        ))}
      </View>
    );
  }

  if (mode === "triple") {
    const [primary, topRight, bottomRight] = props.images;
    if (!primary || !topRight || !bottomRight) return null;
    return (
      <View
        className="w-full max-w-[320px] flex-row overflow-hidden rounded-[20px]"
        style={{ height: 192, gap: HAIRLINE }}
      >
        <View style={{ flex: 3 }} className="overflow-hidden">
          <MessageAttachmentImage
            environmentId={props.environmentId}
            attachmentId={primary.attachment.id}
            name={primary.attachment.name}
            mimeType={primary.attachment.mimeType}
            handoff={primary.handoff}
            fill
            className={cellClassName}
            onPressPreview={props.onPressPreview}
          />
        </View>
        <View style={{ flex: 2, gap: HAIRLINE }} className="overflow-hidden">
          {[topRight, bottomRight].map(({ attachment, handoff }) => (
            <View key={attachment.id} className="flex-1 overflow-hidden">
              <MessageAttachmentImage
                environmentId={props.environmentId}
                attachmentId={attachment.id}
                name={attachment.name}
                mimeType={attachment.mimeType}
                handoff={handoff}
                fill
                className={cellClassName}
                onPressPreview={props.onPressPreview}
              />
            </View>
          ))}
        </View>
      </View>
    );
  }

  const rows = partitionCollageGridRows(props.images);
  return (
    <View
      className="w-full max-w-[320px] overflow-hidden rounded-[20px]"
      style={{ gap: HAIRLINE }}
    >
      {rows.map((row, rowIndex) => (
        <View
          key={row.map((item) => item.attachment.id).join(":") || String(rowIndex)}
          className="flex-row"
          style={{ height: 96, gap: HAIRLINE }}
        >
          {row.map(({ attachment, handoff }) => (
            <View key={attachment.id} className="flex-1 overflow-hidden">
              <MessageAttachmentImage
                environmentId={props.environmentId}
                attachmentId={attachment.id}
                name={attachment.name}
                mimeType={attachment.mimeType}
                handoff={handoff}
                fill
                className={cellClassName}
                onPressPreview={props.onPressPreview}
              />
            </View>
          ))}
        </View>
      ))}
    </View>
  );
}
