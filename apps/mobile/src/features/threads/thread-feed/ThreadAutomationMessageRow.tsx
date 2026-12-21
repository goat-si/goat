import type { MarkdownLinkHandlers, MarkdownStyleSet } from "../AssistantMarkdownBlocks";
import * as Haptics from "expo-haptics";
import type { OrchestrationMessageContext, EnvironmentId, ScheduledTaskId, ThreadId } from "@goat2/contracts";
import { renderAssistantCitationsAsText } from "@goat2/shared/assistantCitations";
import { SymbolView } from "../../../components/ui/AppSymbol";
import { useNavigation } from "@react-navigation/native";
import { Pressable, type ColorValue, View } from "react-native";
import type {
  MarkdownImageRenderer,
  SelectableMarkdownSkill,
} from "../../../native/SelectableMarkdownText";
import { AppText as Text } from "../../../components/ui/AppText";
import { UserMessageCopyButton } from "../UserMessageCopyButton";
import type { ReviewCommentColors } from "../../review/ReviewCommentCard";
import { ThreadDisclosureChevron } from "../thread-work-log";
import { useEnvironmentQuery } from "../../../state/query";
import { serverEnvironment } from "../../../state/server";
import { MarkdownImageAvailableWidthContext } from "../ThreadMarkdownImage";
import { openSettings } from "../../settings/settings-navigation";
import { UserMessageContent } from "./UserMessageContent";

/** Automation prompts are long, repeated runbooks; a folded bubble keeps them out of the way. */
export function ThreadAutomationMessageRow(props: {
  readonly environmentId: EnvironmentId;
  readonly threadId?: ThreadId | null;
  readonly text: string;
  readonly context?: OrchestrationMessageContext;
  readonly scheduledTaskId: ScheduledTaskId | undefined;
  readonly timestampLabel: string;
  readonly expanded: boolean;
  readonly onToggle: () => void;
  readonly bubbleColor: ColorValue;
  readonly bubbleMaxWidth: number | "85%";
  readonly contentMaxWidth: number;
  readonly iconSubtleColor: ColorValue;
  readonly markdownStyles: MarkdownStyleSet;
  readonly reviewCommentColors: ReviewCommentColors;
  readonly skills?: ReadonlyArray<SelectableMarkdownSkill>;
  readonly linkHandlers: MarkdownLinkHandlers;
  readonly renderImage: MarkdownImageRenderer;
}) {
  const navigation = useNavigation();
  const tasks = useEnvironmentQuery(
    props.scheduledTaskId
      ? serverEnvironment.scheduledTasksLive({ environmentId: props.environmentId, input: {} })
      : null,
  );
  const taskTitle = tasks.data?.tasks.find((task) => task.id === props.scheduledTaskId)?.title;
  const summary = taskTitle ?? props.text.trim().split(/\r?\n/, 1)[0] ?? "";

  return (
    <View className="mb-5 items-end">
      <View
        className="min-w-0 rounded-[20px]"
        style={{
          backgroundColor: props.bubbleColor,
          maxWidth: props.bubbleMaxWidth,
          ...(props.expanded ? { width: props.bubbleMaxWidth } : null),
        }}
      >
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={`Automation: ${summary}`}
          accessibilityHint={`Double tap to ${props.expanded ? "hide" : "show"} the prompt.`}
          accessibilityState={{ expanded: props.expanded }}
          hitSlop={4}
          className="min-h-10 flex-row items-center gap-1.5 px-3.5 py-2"
          onPress={() => {
            void Haptics.selectionAsync();
            props.onToggle();
          }}
        >
          <SymbolView
            name="calendar.badge.clock"
            size={14}
            weight="medium"
            tintColorClassName="accent-user-bubble-foreground-muted"
            type="monochrome"
          />
          <Text className="font-goat-medium text-sm text-user-bubble-foreground-muted">
            Automation
          </Text>
          <Text numberOfLines={1} className="min-w-0 shrink text-sm text-user-bubble-foreground">
            {summary}
          </Text>
          <ThreadDisclosureChevron
            expanded={props.expanded}
            collapsedDirection="down"
            size={11}
            tintColor={props.iconSubtleColor}
          />
        </Pressable>
        {props.expanded ? (
          <View className="px-3.5 pb-2.5">
            <MarkdownImageAvailableWidthContext value={props.contentMaxWidth}>
              <UserMessageContent
                text={renderAssistantCitationsAsText(props.text)}
                environmentId={props.environmentId}
                threadId={props.threadId}
                context={props.context}
                markdownStyles={props.markdownStyles}
                reviewCommentColors={props.reviewCommentColors}
                skills={props.skills}
                linkHandlers={props.linkHandlers}
                renderImage={props.renderImage}
              />
            </MarkdownImageAvailableWidthContext>
          </View>
        ) : null}
      </View>
      {props.expanded ? (
        <View className="mt-1 flex-row items-center justify-end gap-2 pr-0.5">
          {props.scheduledTaskId ? (
            <Pressable
              accessibilityRole="link"
              hitSlop={6}
              onPress={() => openSettings(navigation, "SettingsScheduledTasks")}
            >
              <Text className="font-goat-medium text-xs text-foreground-secondary">
                Open automation
              </Text>
            </Pressable>
          ) : null}
          <Text className="font-goat-medium text-xs tabular-nums text-foreground-secondary">
            {props.timestampLabel}
          </Text>
          <UserMessageCopyButton
            text={props.text}
            onCopy={undefined}
            tintColor={props.iconSubtleColor}
          />
        </View>
      ) : null}
    </View>
  );
}
