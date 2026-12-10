import {
  hasGoatBotMarkdown,
  type GoatBotGroupPosition,
  type GoatBotReplyRepository,
} from "@goat/client-runtime/goatBot";
import { memo, useMemo, type ReactNode } from "react";
import { View } from "react-native";

import { goatBotChangeRequestContext } from "./goatBotChangeRequestText";
import { GoatBotCollapsibleBubble } from "./GoatBotCollapsibleBubble";
import { hasGoatBotLiveVisual } from "./goatBotLiveVisuals";
import { GoatBotCard } from "./GoatBotMessageParts";
import { GoatBotTableCard } from "./GoatBotTableCard";
import {
  goatBotReplyPartKeys,
  goatBotReplyPartSource,
  splitGoatBotReply,
} from "./goatBotReplyParts";

/** Words the chat draws as plain text take the message long press; Markdown keeps its native one. */
const plainWords = (text: string) =>
  text.trim() !== "" && !hasGoatBotMarkdown(text) ? text : undefined;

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
   * Each card of plain words takes a long press for Copy, Select text and Share. A card the native
   * Markdown view draws keeps its own long press, which selects text and opens link menus.
   */
  readonly messageActions?: boolean;
}) {
  const parts = useMemo(() => splitGoatBotReply(props.text), [props.text]);
  const keys = useMemo(() => goatBotReplyPartKeys(props.text, parts), [parts, props.text]);
  const repository = useMemo(() => goatBotChangeRequestContext(props.text), [props.text]);
  if (parts.length === 1 && parts[0]?.kind === "prose") {
    const content = (
      <>
        {props.renderText(props.text, repository)}
        {props.footer}
      </>
    );
    if (props.bare) return <View>{content}</View>;
    return (
      <GoatBotCard
        groupPosition={props.groupPosition}
        wide={hasGoatBotLiveVisual(props.text)}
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
        const prose = (
          <>
            {props.renderText(goatBotReplyPartSource(part), repository)}
            {last ? props.footer : null}
          </>
        );
        return props.bare ? (
          <View key={keys[index]}>{prose}</View>
        ) : (
          <GoatBotCard
            key={keys[index]}
            groupPosition={props.groupPosition}
            wide={hasGoatBotLiveVisual(goatBotReplyPartSource(part))}
            actionsText={props.messageActions ? plainWords(goatBotReplyPartSource(part)) : undefined}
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
