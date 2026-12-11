// Parses a scoped thread key (`<environmentId>:<threadId>`) into a ref with the contract's branded ids. The key format
// lives in @goat2/client; the brands come from @goat2/contracts, as v1's own parser made them.
import { EnvironmentId, ThreadId, type ScopedThreadRef } from "@goat2/contracts";
import { parseScopedThreadKey as parseScopedThreadKeyWith } from "@goat2/client/scoped-refs";

const SCOPED_THREAD_ID_MAKERS = { environmentId: EnvironmentId.make, threadId: ThreadId.make } as const;

export function parseScopedThreadKey(key: string): ScopedThreadRef | null {
  return parseScopedThreadKeyWith(key, SCOPED_THREAD_ID_MAKERS);
}
