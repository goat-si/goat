// --bot-files of scripts/mobile-paired-e2e.ts: the bot attaches copies of a folder's files to a reply through the real attachment.deliver.
import * as fs from "node:fs";
import * as path from "node:path";

import type { HostSocket } from "./host-client.ts";
import { SEED_BOT_FILES_PROMPT } from "./fixtures.ts";

/** The files of --bot-files, as many as one attachment.deliver takes. */
export function botFilesIn(folder: string): ReadonlyArray<string> {
  const root = path.resolve(folder);
  const files = fs.readdirSync(root).filter((name) => !name.startsWith(".")).sort().map((name) => path.join(root, name));
  if (files.length === 0 || files.length > 8) throw new Error("--bot-files needs a folder of 1 to 8 files");
  return files;
}

/** Asks the bot. The answer is there once its card is idle again and has moved on. */
export async function askForBotFiles(
  ws: HostSocket, threadId: string, expectedPoolOwner: unknown, cards: ReadonlyMap<string, { readonly status: string }>,
): Promise<() => true | undefined> {
  const card = () => cards.get(threadId) as { readonly status: string; readonly appliedSeq?: number } | undefined;
  const before = card()?.appliedSeq ?? 0;
  await ws.command({ type: "send_input", threadId, text: SEED_BOT_FILES_PROMPT, mode: "followup", expectedPoolOwner });
  return () => {
    const now = card();
    if (now?.status === "failed" || now?.status === "needs_you") throw new Error("the bot could not send its files; see host.log");
    return now?.status === "idle" && (now.appliedSeq ?? 0) > before + 2 ? true : undefined;
  };
}
