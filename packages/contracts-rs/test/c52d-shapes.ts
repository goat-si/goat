import { isKnownTurnItem, isKnownTurnItemBody } from "../src/index.js";
import type { TurnItem, TurnItemBody } from "../src/index.js";

function bodyText(body: TurnItemBody): string | undefined {
  if (isKnownTurnItemBody(body) && body.type === "reasoning") return body.text;
}
function itemText(item: TurnItem): string | undefined {
  if (isKnownTurnItem(item) && item.type === "reasoning") return item.text;
}
void [bodyText, itemText];
