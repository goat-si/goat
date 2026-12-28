import type { OfficePackId } from "./officePacks.ts";
import type { OfficePackFailureCode } from "./officePackStore.ts";

export type OfficePackRequest = {
  readonly pack: OfficePackId;
  /** Hashes the stored files first: an engine just refused one of them. */
  readonly recheck: boolean;
  /** A worker went silent before. This one takes no lock and leaves the folder alone: either may be what froze. */
  readonly withoutStorage: boolean;
};

/** Every reply also says that the worker still runs. The page ends one that goes silent (officePackSession.ts). */
export type OfficePackReply =
  | { readonly type: "working" }
  /** Another window may have the lock: said at the start and whenever its download moves. */
  | { readonly type: "waiting" }
  | { readonly type: "progress"; readonly receivedBytes: number; readonly totalBytes: number }
  | { readonly type: "ready"; readonly files: Readonly<Record<string, Blob>>; readonly saved: boolean }
  | { readonly type: "error"; readonly code: OfficePackFailureCode };
