// Moving between bots with the previous and next shortcuts, in the order Bot Home shows them (botHomeModel.ts homeBotOrder).

/** The bot beside `current` in that order (wrapping); the first bot when none is open. Null without bots. */
export function stepBotId(ids: readonly string[], current: string | null, direction: 1 | -1): string | null {
  if (ids.length === 0) return null;
  const at = current === null ? -1 : ids.indexOf(current);
  if (at < 0) return ids[0] ?? null;
  return ids[(at + direction + ids.length) % ids.length] ?? null;
}
