import type { GoatBotReplyRepository } from "@goat/client-runtime/goatBot";
import { useMemo, type ReactNode } from "react";
import { View } from "react-native";

import { goatBotChangeRequestContext } from "./goatBotChangeRequestText";
import { GoatBotCard } from "./GoatBotMessageParts";
import { GoatBotTableCard } from "./GoatBotTableCard";
import {
  goatBotReplyPartKeys,
  goatBotReplyPartSource,
  splitGoatBotReply,
} from "./goatBotReplyParts";

/**
 * A bot reply as cards: its words, then each table in a card of its own, then the words after it.
 * A reply without a table stays one card.
 */
export function GoatBotReplyCards(props: {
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
}) {
  const parts = useMemo(() => splitGoatBotReply(props.text), [props.text]);
  const keys = useMemo(() => goatBotReplyPartKeys(props.text, parts), [parts, props.text]);
  const repository = useMemo(() => goatBotChangeRequestContext(props.text), [props.text]);
  const Words = props.bare ? View : GoatBotCard;
  if (parts.length === 1 && parts[0]?.kind === "prose") {
    return (
      <Words>
        {props.renderText(props.text, repository)}
        {props.footer}
      </Words>
    );
  }
  return (
    <View className={props.bare ? "gap-3" : "gap-1"}>
      {parts.map((part, index) => {
        const last = index === parts.length - 1;
        return part.kind === "table" ? (
          <GoatBotTableCard
            key={keys[index]}
            columns={part.columns}
            markdown={goatBotReplyPartSource(part)}
          >
            {props.renderText(goatBotReplyPartSource(part), repository)}
          </GoatBotTableCard>
        ) : (
          <Words key={keys[index]}>
            {props.renderText(goatBotReplyPartSource(part), repository)}
            {last ? props.footer : null}
          </Words>
        );
      })}
      {parts.at(-1)?.kind === "table" && props.footer ? (
        <Words>{props.footer}</Words>
      ) : null}
    </View>
  );
}
