import type { GoatBotMention } from "@goat2/client-runtime/goatBot";

import { formatGoatBotAtHandle } from "./goatBotAtTag";
import type { GoatBotTriggerBot } from "./goatBotComposerTriggers";

const MENTION_TOKEN = /(^|[\s([{"'.,!?;:\u3001\u3002])@([\p{L}\p{N}_-]+)/gu;

const KOREAN_PARTICLES = [
  "한테서",
  "에게는",
  "에게서",
  "한테",
  "에게",
  "이랑",
  "하고",
  "에서",
  "으로",
  "부터",
  "까지",
  "보다",
  "처럼",
  "같이",
  "랑",
  "은",
  "는",
  "이",
  "가",
  "을",
  "를",
  "와",
  "과",
  "의",
  "도",
  "만",
  "로",
] as const;

const mentionKey = (value: string) => value.normalize("NFC").trim().replace(/^@+/, "").toLowerCase();

function candidateKeys(bot: GoatBotTriggerBot): ReadonlyArray<string> {
  const keys = [
    mentionKey(formatGoatBotAtHandle(bot.name, bot.botId)),
    mentionKey(bot.name),
    mentionKey(bot.botId),
  ].filter((k) => k.length > 0);
  return [...new Set(keys)];
}

function matchBotForToken(
  rawToken: string,
  bots: ReadonlyArray<GoatBotTriggerBot>,
): GoatBotTriggerBot | undefined {
  const key = mentionKey(rawToken);
  if (key.length === 0) return undefined;
  // Exact handle / name / id match first.
  const exact = bots.find((bot) => candidateKeys(bot).includes(key));
  if (exact !== undefined) return exact;
  // Korean postposition attached directly to a bot handle (e.g. `@셔플한테`, `@셔플에게`).
  for (const particle of KOREAN_PARTICLES) {
    if (!key.endsWith(particle) || key.length <= particle.length) continue;
    const stem = key.slice(0, key.length - particle.length);
    const matched = bots.find((bot) => candidateKeys(bot).includes(stem));
    if (matched !== undefined) return matched;
  }
  return undefined;
}

/**
 * Extracts active bots tagged inline with `@<handle>` in a bot chat message (order of appearance,
 * deduplicated by `botId`). Unrecognized `@handles`, email addresses, and inline code spans are
 * ignored so they remain ordinary text and never block sending.
 */
export function extractBotMentions(
  text: string,
  bots: ReadonlyArray<GoatBotTriggerBot>,
): ReadonlyArray<GoatBotMention> {
  if (bots.length === 0 || !text.includes("@")) return [];
  // Strip fenced and inline code spans so code tokens like `@decorator` or example `@bot` text
  // inside code blocks are never extracted as bot tags.
  const outsideCode = text
    .replace(/```[\s\S]*?```/g, (block) => " ".repeat(block.length))
    .replace(/`[^`\n]*`/g, (span) => " ".repeat(span.length));
  const seen = new Set<string>();
  const mentions: Array<GoatBotMention> = [];
  MENTION_TOKEN.lastIndex = 0;
  let match: RegExpExecArray | null;
  while ((match = MENTION_TOKEN.exec(outsideCode)) !== null) {
    const token = match[2];
    if (token === undefined) continue;
    const bot = matchBotForToken(token, bots);
    if (bot === undefined || seen.has(bot.botId)) continue;
    seen.add(bot.botId);
    const name = bot.name.trim();
    mentions.push({
      botId: bot.botId,
      ...(name.length > 0 ? { name } : {}),
    });
  }
  return mentions;
}
