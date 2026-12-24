// The composer's way into a cloud start. It loads with the thread screen, so everything behind it waits until a cloud account is chosen.
import type { HostClient } from "../host/client.ts";
import { webT } from "../i18n/index.ts";
import { readCloudDraft } from "./cloudDraftStore.ts";
import type { ComposerCloudStart } from "./startCloudAgent.ts";

/** False: no cloud account is chosen, so the draft starts as a thread. held: nothing started and the draft stays. message null: the
 * panel or a dialog already said why. */
export async function sendToCloud(client: HostClient, input: ComposerCloudStart, on: { readonly sent: () => void; readonly held: (message: string | null) => void }): Promise<boolean> {
  if (!readCloudDraft().target) return false;
  const flow = await import("./startCloudAgent.ts").catch(() => null);
  if (!flow) on.held(webT("app.chunkLoadFailed"));
  else {
    const result = await flow.startCloudFromComposer(client, input);
    if (result.sent) on.sent();
    else on.held(result.message);
  }
  return true;
}
