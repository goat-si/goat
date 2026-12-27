import { newId } from "@goat2/client";
import type { HostClient } from "./client.ts";

/**
 * Keys of writes whose answer was lost (unknown_outcome), per client and exact body. A write forwarded to the machine
 * that owns a thread is retried with the same key so that machine's dedupe answers it instead of applying it twice
 * (crates/goat2-host-core/src/mcp/remote_dispatch.rs ui_thread_control: "retry with the same request key"). Each
 * outstanding write keeps its own key, whatever other writes do meanwhile; an answered write (applied or refused)
 * frees it. Bounded: the oldest entries go first.
 */
const uncertain = new WeakMap<object, Map<string, string>>();
const MAX_UNCERTAIN = 64;

export async function commandKeepingUncertainKey<T extends Parameters<HostClient["command"]>[0]>(
  client: Pick<HostClient, "command">,
  body: T,
  /** False sends the write as usual (a fresh key per call). */
  keep = true,
): ReturnType<HostClient["command"]> {
  if (!keep) return client.command(body);
  let keys = uncertain.get(client);
  if (!keys) { keys = new Map(); uncertain.set(client, keys); }
  const fingerprint = JSON.stringify(body);
  const key = keys.get(fingerprint) ?? newId();
  const result = await client.command(body, key);
  keys.delete(fingerprint);
  if (!result.ok && result.error?.code === "unknown_outcome") {
    keys.set(fingerprint, key);
    for (const oldest of keys.keys()) {
      if (keys.size <= MAX_UNCERTAIN) break;
      keys.delete(oldest);
    }
  }
  return result;
}
