import type {
  MemoryDreamPendingApproval,
  TurnMemoryReceipt,
  TurnMemoryReceiptEntry,
} from "@goat2/contracts-rs";
import type { CommandBody, CommandResult, ThreadId } from "./wire.ts";
import type { Transport } from "./transport.ts";
import {
  buildBody,
  classifyError,
  execCommand,
  isRecord,
  optionalField,
  pickField,
  readBool,
  readNonEmptyString,
  readString,
  readStringArray,
  runCommand,
  type MemoryClientLike,
  type MemoryCommandOutcome,
} from "./memory.ts";

async function execNullableCommand<T>(
  client: MemoryClientLike,
  body: CommandBody,
  transport: Transport | null | undefined,
  invalidMessage: string,
  extract: (result: CommandResult) => T | null | undefined,
): Promise<MemoryCommandOutcome<T | null>> {
  const call = await runCommand(client, body, transport);
  if (!call.ok) return call;
  if (!call.result.ok) return { ok: false, ...classifyError(call.result) };
  const parsed = extract(call.result);
  return parsed === undefined
    ? { ok: false, kind: "failed", message: invalidMessage }
    : { ok: true, value: parsed };
}

function parsePendingL1Item(raw: unknown): {
  readonly runId: string;
  readonly at: string;
  readonly baseSha256: string;
  readonly proposedContent: string;
  readonly unifiedDiff: string;
  readonly path?: string;
} | null {
  if (!isRecord(raw)) return null;
  const runId = readNonEmptyString(pickField(raw, "runId", "run_id"));
  const at = readNonEmptyString(pickField(raw, "at"));
  const baseSha256 = readNonEmptyString(pickField(raw, "baseSha256", "base_sha256"));
  const proposedContent = readString(pickField(raw, "proposedContent", "proposed_content"));
  const unifiedDiff = readString(pickField(raw, "unifiedDiff", "unified_diff"));
  const path = readNonEmptyString(pickField(raw, "path")) ?? undefined;
  if (!runId || !at || !baseSha256 || proposedContent === null || unifiedDiff === null) {
    return null;
  }
  return {
    runId,
    at,
    baseSha256,
    proposedContent,
    unifiedDiff,
    ...(path ? { path } : {}),
  };
}

export async function memoryDreamPending(
  client: MemoryClientLike,
  transport?: Transport | null,
): Promise<MemoryCommandOutcome<MemoryDreamPendingApproval | null>> {
  return execNullableCommand(
    client,
    buildBody("memory_dream_pending"),
    transport,
    "Invalid pending dream review response.",
    (r) => {
      if (!isRecord(r.value)) return undefined;
      const raw = pickField(r.value, "memoryDreamPending", "memory_dream_pending");
      if (raw === undefined || raw === null) return null;
      const primary = parsePendingL1Item(raw);
      if (!primary) return undefined;
      const rawApprovals = isRecord(raw) ? pickField(raw, "approvals") : undefined;
      const parsedApprovals = Array.isArray(rawApprovals)
        ? rawApprovals.map(parsePendingL1Item).filter((item): item is NonNullable<typeof item> => item !== null)
        : [];
      return {
        ...primary,
        ...(parsedApprovals.length > 0 ? { approvals: parsedApprovals } : {}),
      };
    },
  );
}

export async function memoryDreamResolve(
  client: MemoryClientLike,
  input: { readonly approve: boolean; readonly expectedRunId?: string },
  transport?: Transport | null,
): Promise<MemoryCommandOutcome<boolean>> {
  return execCommand(
    client,
    buildBody("memory_dream_resolve", { approve: input.approve, expectedRunId: input.expectedRunId }),
    transport,
    "Invalid dream review resolution response.",
    (r) => {
      const resolved = isRecord(r.value)
        ? pickField(r.value, "memoryDreamResolved", "memory_dream_resolved")
        : undefined;
      return typeof resolved === "boolean" ? resolved : null;
    },
  );
}

const TURN_MEMORY_ENTRY_KINDS: ReadonlySet<string> = new Set([
  "recalled", "provided", "read", "write", "forgotten",
]);

function parseTurnMemoryReceiptEntry(raw: unknown): TurnMemoryReceiptEntry | null {
  if (!isRecord(raw)) return null;
  const id = readNonEmptyString(pickField(raw, "id"));
  const kind = readString(pickField(raw, "kind"));
  const recordedAt = readNonEmptyString(pickField(raw, "recordedAt", "recorded_at"));
  if (!id || !kind || !TURN_MEMORY_ENTRY_KINDS.has(kind) || !recordedAt) return null;
  return {
    id,
    kind: kind as TurnMemoryReceiptEntry["kind"],
    ...optionalField("memoryId", readString(pickField(raw, "memoryId", "memory_id"))),
    ...optionalField("path", readString(pickField(raw, "path"))),
    ...optionalField("scope", readString(pickField(raw, "scope"))),
    ...optionalField("source", readString(pickField(raw, "source"))),
    ...optionalField("query", readString(pickField(raw, "query"))),
    ...optionalField("excerpt", readString(pickField(raw, "excerpt"))),
    ...optionalField("revisionId", readString(pickField(raw, "revisionId", "revision_id"))),
    recordedAt,
  };
}

export async function memoryTurnReceipt(
  client: MemoryClientLike,
  input: { readonly threadId: ThreadId; readonly turnId: string },
  transport?: Transport | null,
): Promise<MemoryCommandOutcome<TurnMemoryReceipt | null>> {
  return execNullableCommand(
    client,
    buildBody("memory_turn_receipt", { threadId: input.threadId, turnId: input.turnId }),
    transport,
    "Invalid turn memory receipt response.",
    (r) => {
      if (!isRecord(r.value)) return undefined;
      const raw = pickField(r.value, "memoryTurnReceipt", "memory_turn_receipt");
      if (raw === undefined || raw === null) return null;
      if (!isRecord(raw)) return undefined;
      const threadId = readNonEmptyString(pickField(raw, "threadId", "thread_id"));
      const turnId = readNonEmptyString(pickField(raw, "turnId", "turn_id"));
      const updatedAt = readNonEmptyString(pickField(raw, "updatedAt", "updated_at"));
      const rawEntries = pickField(raw, "entries");
      if (!threadId || !turnId || !updatedAt || !Array.isArray(rawEntries)) return undefined;
      const entries = rawEntries.map(parseTurnMemoryReceiptEntry);
      if (entries.some((entry) => entry === null)) return undefined;
      return {
        threadId,
        turnId,
        entries: entries as TurnMemoryReceiptEntry[],
        recalledIds: readStringArray(pickField(raw, "recalledIds", "recalled_ids")),
        writtenIds: readStringArray(pickField(raw, "writtenIds", "written_ids")),
        truncated: readBool(pickField(raw, "truncated"), false),
        incomplete: readBool(pickField(raw, "incomplete"), false),
        updatedAt,
      };
    },
  );
}
