import { pinReplyOverrideOwner, replyOverrideKey, retireReplyOverrideOwner } from "@goat2/client-runtime/goatBot";
import * as Schema from "effect/Schema";

import { writeFileAtomically } from "../../lib/atomic-file";
import { SerializedAsyncQueue } from "../../lib/serialized-async-queue";
import { loadFileSystem } from "../../native/lazyNativeModules";
import { sameOwner, type ExpectedPoolOwner } from "./mobilePoolOwner";

const decode = Schema.decodeUnknownSync(Schema.Union([
  Schema.Struct({ kind: Schema.Literal("owner"), owner: Schema.Struct({
    clusterId: Schema.String, nodeId: Schema.String, generation: Schema.String, rosterRevision: Schema.String,
  }) }),
  Schema.Struct({ kind: Schema.Literal("standalone") }),
  Schema.Struct({ kind: Schema.Literal("unavailable") }),
]));

type Reading = ExpectedPoolOwner | null | undefined;
const writes = new SerializedAsyncQueue();

async function pinFile(threadId: string, clientRequestId: string) {
  const { File, Paths } = await loadFileSystem();
  const key = replyOverrideKey(threadId, clientRequestId);
  return new File(Paths.document, `bot-reply-${encodeURIComponent(key)}.json`);
}

// Serialize the complete read-or-create, so concurrent dock mounts cannot overwrite
// the first tap. Only the reading crosses restarts, never the held text or a route.
export function keepReplyOverrideOwner(threadId: string, clientRequestId: string, tap: Reading) {
  return writes.run(async () => {
    const file = await pinFile(threadId, clientRequestId);
    const exists = file.exists;
    let saved = tap;
    if (exists) {
      const record = decode(JSON.parse(await file.text()));
      saved = record.kind === "owner" ? record.owner : record.kind === "standalone" ? undefined : null;
    }
    const pinned = pinReplyOverrideOwner(threadId, clientRequestId, () => saved);
    if (!exists) {
      const record = pinned ? { kind: "owner", owner: pinned }
        : { kind: pinned === undefined ? "standalone" : "unavailable" };
      await writeFileAtomically(file, JSON.stringify(record));
    }
    return tap !== null && saved !== null && pinned !== null &&
      sameOwner(pinned, saved) && sameOwner(pinned, tap) ? pinned : null;
  });
}

export async function releaseReplyOverrideOwner(threadId: string, clientRequestId: string) {
  retireReplyOverrideOwner(threadId, clientRequestId);
  try {
    await writes.run(async () => {
      const file = await pinFile(threadId, clientRequestId);
      if (file.exists) file.delete();
    });
  } catch {
    // Never ask for a resend after a confirmed resolution.
    console.warn("Could not remove a resolved bot reply owner.");
  }
}
