import {
  type GoatBotGroupPosition,
  type GoatBotReplyRepository,
} from "@goat2/client-runtime/goatBot";
import { memo, useMemo, type ReactNode } from "react";
import { View } from "react-native";

import { goatBotChangeRequestContext } from "./goatBotChangeRequestText";
import { GoatBotCollapsibleBubble } from "./GoatBotCollapsibleBubble";
import { hasGoatBotInlineMedia, hasGoatBotLiveVisual } from "./goatBotLiveVisuals";
import { GoatBotCard } from "./GoatBotMessageParts";
import { GoatBotMessageCopyButton } from "./GoatBotMessageActions";
import { GoatBotTableCard } from "./GoatBotTableCard";
import {
  goatBotReplyPartKeys,
  goatBotReplyPartSource,
  splitGoatBotReply,
} from "./goatBotReplyParts";

/**
 * Every card with words, plain or Markdown, takes the message long press. A live visual keeps its
 * page's own touches.
 */
const plainWords = (text: string) =>
  text.trim() !== "" && !hasGoatBotLiveVisual(text) ? text : undefined;

/**
 * A bot reply as cards: its words, then each table in a card of its own, then the words after it.
 * A reply without a table stays one card.
 */
export const GoatBotReplyCards = memo(function GoatBotReplyCards(props: {
  /** The reply as the bot wrote it. */
  readonly text: string;
  /**
   * Draws one stretch of the reply the way the chat draws bot words, with the repository the whole
   * reply's pull request links name, so every card reads them alike.
   */
  readonly renderText: (text: string, repository: GoatBotReplyRepository | null) => ReactNode;
  /** Shown under the reply's last words, such as a memory link. */
  readonly footer?: ReactNode;
  /** Words without the chat's bubble, for a reply read on a page of its own. */
  readonly bare?: boolean;
  /** Position within a consecutive group of bot bubbles; softens touching inner-left corners. */
  readonly groupPosition?: GoatBotGroupPosition;
  /** Fold very long non-streaming replies in-place with a Show more toggle. */
  readonly collapsible?: boolean;
  readonly streaming?: boolean;
  /**
   * Each card of words, plain or Markdown, takes a long press for the platform menu with Copy,
   * Select text and Share; links inside keep their own taps.
   */
  readonly messageActions?: boolean;
}) {
  const parts = useMemo(() => splitGoatBotReply(props.text), [props.text]);
  const keys = useMemo(() => goatBotReplyPartKeys(props.text, parts), [parts, props.text]);
  const repository = useMemo(() => goatBotChangeRequestContext(props.text), [props.text]);
  if (parts.length === 1 && parts[0]?.kind === "prose") {
    const liveVisual = hasGoatBotLiveVisual(props.text);
    const wideCopy =
      !props.bare && props.messageActions && liveVisual && props.text.trim() !== "" ? (
        <GoatBotMessageCopyButton text={props.text} />
      ) : null;
    const content = (
      <>
        {props.renderText(props.text, repository)}
        {props.footer}
        {wideCopy}
      </>
    );
    if (props.bare) return <View>{content}</View>;
    return (
      <GoatBotCard
        groupPosition={props.groupPosition}
        wide={liveVisual || hasGoatBotInlineMedia(props.text)}
        actionsText={props.messageActions ? plainWords(props.text) : undefined}
      >
        {props.collapsible ? (
          <GoatBotCollapsibleBubble
            text={props.text}
            streaming={props.streaming}
            fadeSurface="bubble"
          >
            {content}
          </GoatBotCollapsibleBubble>
        ) : (
          content
        )}
      </GoatBotCard>
    );
  }
  const body = (
    <View className={props.bare ? "gap-3" : "gap-1"}>
      {parts.map((part, index) => {
        const last = index === parts.length - 1;
        if (part.kind === "table") {
          return (
            <GoatBotTableCard
              key={keys[index]}
              columns={part.columns}
              markdown={goatBotReplyPartSource(part)}
            >
              {props.renderText(goatBotReplyPartSource(part), repository)}
            </GoatBotTableCard>
          );
        }
        const partText = goatBotReplyPartSource(part);
        const liveVisual = hasGoatBotLiveVisual(partText);
        const wideCopy =
          !props.bare && props.messageActions && liveVisual && partText.trim() !== "" ? (
            <GoatBotMessageCopyButton text={partText} />
          ) : null;
        const prose = (
          <>
            {props.renderText(partText, repository)}
            {last ? props.footer : null}
            {wideCopy}
          </>
        );
        return props.bare ? (
          <View key={keys[index]}>{prose}</View>
        ) : (
          <GoatBotCard
            key={keys[index]}
            groupPosition={props.groupPosition}
            wide={liveVisual || hasGoatBotInlineMedia(partText)}
            actionsText={props.messageActions ? plainWords(partText) : undefined}
          >
            {prose}
          </GoatBotCard>
        );
      })}
      {parts.at(-1)?.kind === "table" && props.footer ? (
        props.bare ? (
          <View>{props.footer}</View>
        ) : (
          <GoatBotCard>{props.footer}</GoatBotCard>
        )
      ) : null}
    </View>
  );
  if (props.bare || !props.collapsible) return body;
  return (
    <GoatBotCollapsibleBubble
      text={props.text}
      streaming={props.streaming}
      fadeSurface="screen"
    >
      {body}
    </GoatBotCollapsibleBubble>
  );
});
