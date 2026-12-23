// Parity-Pair: crates/goat2-client-core/src/composer_subagent/bot_address.rs
// The Korean particles that say who a message is for. 에게, 한테 and 께, also with 만, 도 or 는, turn a bot's name into
// "to name", so "@GOAT에게" still finds GOAT. 에게서 and 한테서 say who something came from: they name no recipient.

const TO_PARTICLE = /(?:(?:에게|한테|께)(?:만|도|는)?|에겐|한텐)$/;

/** A name with the particle that addresses it, such as "GOAT" and "에게만". */
export interface KoreanAddress {
  readonly name: string;
  readonly particle: string;
}

/** The name in front of a "to" particle at the end of text, or null when there is none. */
export function koreanAddress(text: string): KoreanAddress | null {
  const composed = text.normalize("NFC");
  const match = TO_PARTICLE.exec(composed);
  if (match === null) return null;
  const name = composed.slice(0, match.index);
  return name.trim() === "" ? null : { name, particle: match[0] };
}

const cleanHandle = (value: string): string =>
  value.normalize("NFC").trim().replace(/^@+/, "").trim().replace(/\s+/g, "-").replace(/[^\p{Alphabetic}\p{N}_-]/gu, "");

/** The handle a bot is addressed with: its name with hyphens for spaces, else its id, else "bot". */
export function formatBotHandle(name: string, botId: string): string {
  const handle = cleanHandle(name).split("-").filter(Boolean).join("-");
  const separator = botId.indexOf("::");
  return handle || cleanHandle(separator < 0 ? botId : botId.slice(separator + 2)) || "bot";
}

/**
 * The spellings besides its name that find a bot in an "@" menu: its handle, and both with the particle the query ends
 * with. A query without a particle adds none, so typing a particle alone lists nobody.
 */
export function botMentionAliases(query: string, name: string, botId: string): readonly string[] {
  const shown = name.trim();
  const handle = formatBotHandle(shown, botId);
  const particle = koreanAddress(query.trim())?.particle;
  const aliases = [handle, ...(particle === undefined ? [] : [shown && shown + particle, handle + particle])];
  return [...new Set(aliases)].filter((alias) => alias !== "" && alias !== shown);
}
