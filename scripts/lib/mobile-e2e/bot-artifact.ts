// --bot-artifact of scripts/mobile-paired-e2e.ts: a real artifact on the scratch host, and a long bot reply that names it below the
// height at which a phone folds the reply.
import * as fs from "node:fs";

import type { HostSocket } from "./host-client.ts";
import { replayScript, SEED_ARTIFACT, SEED_BOT_ARTIFACT_PROMPT } from "./fixtures.ts";

/** Makes the artifact and puts its id into the replay script. Call it before the bot's agent starts and reads the script. */
export async function makeBotArtifact(ws: HostSocket, replayFile: string, botFiles: ReadonlyArray<string>): Promise<void> {
  const made = await ws.command({ type: "artifact_create", ...SEED_ARTIFACT });
  const artifactId = (made.artifactWrite as { artifact: { artifactId: string } }).artifact.artifactId;
  fs.writeFileSync(replayFile, JSON.stringify(replayScript(undefined, artifactId, botFiles)));
}

/** Asks the bot. The answer is there once its card is idle again and has moved on. */
export async function askForBotArtifact(
  ws: HostSocket, threadId: string, expectedPoolOwner: unknown, cards: ReadonlyMap<string, { readonly status: string }>,
): Promise<() => true | undefined> {
  const card = () => cards.get(threadId) as { readonly status: string; readonly appliedSeq?: number } | undefined;
  const before = card()?.appliedSeq ?? 0;
  await ws.command({ type: "send_input", threadId, text: SEED_BOT_ARTIFACT_PROMPT, mode: "followup", expectedPoolOwner });
  return () => (card()?.status === "idle" && (card()?.appliedSeq ?? 0) > before + 2 ? true : undefined);
}
