import { useState } from "react";

/**
 * Whether the chat stays drawn behind its own settings sheet. It holds from the moment the sheet
 * covers a live conversation until the sheet goes. A new connection key (generation, home or
 * account) or the conversation no longer being live while covered releases it, and it stays
 * released for the rest of that cover even if the conversation comes back.
 */
export function useGoatBotOwnSheetCover(covered: boolean, live: boolean, connectionKey: string | null): boolean {
  const [cover, setCover] = useState<{ readonly key: string | null; readonly released: boolean } | null>(null);
  if (!covered) {
    if (cover !== null) setCover(null);
    return false;
  }
  if (cover === null) {
    setCover({ key: connectionKey, released: !live });
    return live;
  }
  if (!cover.released && (!live || cover.key !== connectionKey)) {
    setCover({ key: cover.key, released: true });
    return false;
  }
  return !cover.released;
}
