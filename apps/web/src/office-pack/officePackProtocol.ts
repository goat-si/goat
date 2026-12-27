import type { OfficePackId } from "./officePacks.ts";
import type { OfficePackFailureCode } from "./officePackStore.ts";

/** `recheck` hashes the stored files first: an engine just refused one of them. */
export type OfficePackRequest = { readonly pack: OfficePackId; readonly recheck: boolean };

export type OfficePackReply =
  | { readonly type: "progress"; readonly receivedBytes: number; readonly totalBytes: number }
  | { readonly type: "ready"; readonly files: Readonly<Record<string, Blob>>; readonly saved: boolean }
  | { readonly type: "error"; readonly code: OfficePackFailureCode };
