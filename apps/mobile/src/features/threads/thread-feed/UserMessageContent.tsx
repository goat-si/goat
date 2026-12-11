import type { MarkdownLinkHandlers, MarkdownStyleSet } from "../AssistantMarkdownBlocks";
import * as Dialog from "../../../components/ui/Dialog";
import {
  enrichedContextLinkCustomization,
  withChipIcon,
} from "../../../native/useEnrichedLinkVariants";
import { GOAT_CONTEXT_LINK_PROTOCOL } from "@goat2/contracts/legacyT3Names";
import * as Haptics from "expo-haptics";
import type { OrchestrationMessageContext, EnvironmentId } from "@goat2/contracts";
import { encodeComposerContextFragment } from "@goat2/shared/composerContextClipboard";
import {
  parseComposerContextHref,
  replaceComposerContextReferences,
  formatComposerContextReference,
} from "@goat2/shared/composerContextReferences";
import { ComposerContextSheet } from "../../../components/ComposerContextSheet";
import { writeComposerContextClipboard } from "../../../lib/composerContextClipboard";
import { useNavigation } from "@react-navigation/native";
import { useState } from "react";
import { View } from "react-native";
import {
  SelectableMarkdownText,
  type MarkdownImageRenderer,
  type SelectableMarkdownSkill,
} from "../../../native/SelectableMarkdownText";
import { parseReviewCommentMessageSegments } from "../../review/reviewCommentSelection";
import { ReviewCommentCard, type ReviewCommentColors } from "../../review/ReviewCommentCard";
import { useLiveThreadLinkLabels, useContextChipIcons } from "../../../state/entities";
import { useThreadSelection } from "../../../state/use-thread-selection";
import { composerDocumentAttachmentRecord } from "../../../lib/composerContext";
import { useOpenLinkedThread } from "../useOpenLinkedThread";

type UserMessageContentProps = {
  readonly text: string;
  readonly environmentId: EnvironmentId;
  readonly context?: OrchestrationMessageContext;
  readonly markdownStyles: MarkdownStyleSet;
  readonly reviewCommentColors: ReviewCommentColors;
  readonly skills?: ReadonlyArray<SelectableMarkdownSkill>;
  readonly linkHandlers: MarkdownLinkHandlers;
  readonly renderImage: MarkdownImageRenderer;
};

export function UserMessageContent(props: UserMessageContentProps) {
  const [selected, setSelected] = useState<{ contextId: string; label: string } | null>(null);
  const navigation = useNavigation();
  const openLinkedThread = useOpenLinkedThread();
  const { selectedThread } = useThreadSelection();
  const liveText = useLiveThreadLinkLabels(props.text, props.environmentId);
  const threadIcons = useContextChipIcons(props.environmentId, liveText, props.context?.records);
  const text = replaceComposerContextReferences(liveText, (ref) => {
    const available = props.context?.records.some((record) => record.contextId === ref.contextId);
    return `[${ref.label}${available ? "" : " (unavailable)"}](${GOAT_CONTEXT_LINK_PROTOCOL}://v1/${ref.kind}/${ref.contextId})`;
  });
  const onLinkPress = (href: string) => {
    const reference = parseComposerContextHref(href);
    if (!reference) return props.linkHandlers.onLinkPress?.(href);
    const record = props.context?.records.find(
      (record) => record.contextId === reference.contextId,
    );
    if (record?.kind === "mention" && "path" in record) {
      props.linkHandlers.onLinkPress?.(record.path);
      return;
    }
    if (record?.kind === "thread" && "threadId" in record) {
      openLinkedThread({
        environmentId: String(record.environmentId),
        threadId: String(record.threadId),
      });
      return;
    }
    const document = composerDocumentAttachmentRecord(record);
    if (document) {
      navigation.navigate("ThreadAttachment", {
        environmentId: String(props.environmentId),
        ...(selectedThread ? { threadId: String(selectedThread.id) } : {}),
        attachmentId: document.attachmentId,
        name: document.name,
        mimeType: document.mimeType,
        sizeBytes: String(document.sizeBytes),
      });
      return;
    }
    setSelected({ contextId: reference.contextId, label: record?.label ?? "Context unavailable" });
  };
  return (
    <>
      <UserMessageMarkdownContent
        {...props}
        text={text}
        linkHandlers={{
          ...props.linkHandlers,
          onLinkPress,
          fileContextMenu: (href) => {
            const reference = parseComposerContextHref(href);
            if (!reference) return props.linkHandlers.fileContextMenu(href);
            const record = props.context?.records.find(
              (item) => item.contextId === reference.contextId,
            );
            return {
              title: record?.label ?? "Context unavailable",
              actions: [
                { id: "open-context", title: "Open context" },
                { id: "copy-context", title: "Copy context", disabled: !record },
              ],
            };
          },
          onFileContextMenuAction: (href, actionId) => {
            const reference = parseComposerContextHref(href);
            if (!reference) return props.linkHandlers.onFileContextMenuAction(href, actionId);
            if (actionId === "open-context") return onLinkPress(href);
            const record = props.context?.records.find(
              (item) => item.contextId === reference.contextId,
            );
            if (actionId === "copy-context" && record) {
              void writeComposerContextClipboard(
                formatComposerContextReference({
                  ...reference,
                  label: record.label,
                }),
                {
                  version: 1,
                  source: { environmentId: props.environmentId },
                  records: [record],
                },
              )
                .then(() => Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success))
                .catch(() => {
                  Dialog.alert("Could not copy context", "Try copying this context again.");
                });
            }
          },
          linkCustomization: (href) =>
            withChipIcon(
              enrichedContextLinkCustomization(href, props.context?.records ?? []) ??
                props.linkHandlers.linkCustomization?.(href),
              threadIcons.get(href),
            ),
        }}
      />
      {selected ? (
        <ComposerContextSheet
          label={selected.label}
          environmentId={props.environmentId}
          records={props.context?.records}
          record={props.context?.records.find((record) => record.contextId === selected.contextId)}
          onClose={() => setSelected(null)}
        />
      ) : null}
    </>
  );
}

function UserMessageMarkdownContent(props: UserMessageContentProps) {
  const text = props.text;
  const segments = parseReviewCommentMessageSegments(text);
  const hasReviewComment = segments.some((segment) => segment.kind === "review-comment");
  const contextClipboardFragment = props.context
    ? (encodeComposerContextFragment({
        version: 1,
        source: { environmentId: props.environmentId },
        records: props.context.records,
      }) ?? undefined)
    : undefined;
  if (!hasReviewComment) {
    return (
      <SelectableMarkdownText
        markdown={text}
        contextClipboardFragment={contextClipboardFragment}
        skills={props.skills}
        textStyle={props.markdownStyles.nativeTextStyle}
        preserveLeadingWhitespace
        {...props.linkHandlers}
        renderImage={props.renderImage}
      />
    );
  }

  return (
    <View className="w-full gap-2">
      {segments.map((segment) => {
        if (segment.kind === "review-comment") {
          return (
            <ReviewCommentCard
              key={segment.comment.id}
              comment={segment.comment}
              colors={props.reviewCommentColors}
            />
          );
        }

        const text = segment.text.trim();
        if (text.length === 0) {
          return null;
        }

        return (
          <SelectableMarkdownText
            key={segment.id}
            markdown={text}
            contextClipboardFragment={contextClipboardFragment}
            skills={props.skills}
            textStyle={props.markdownStyles.nativeTextStyle}
            preserveLeadingWhitespace
            {...props.linkHandlers}
            renderImage={props.renderImage}
          />
        );
      })}
    </View>
  );
}
