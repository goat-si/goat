import type { CommandValue, MemoryStatusSnapshot } from "@goat2/contracts-rs";
import { MEMORY_DEFAULT_SEMANTIC_MODEL_ID } from "@goat2/client";
import * as Effect from "effect/Effect";
import * as Stream from "effect/Stream";
import type { CommandBody } from "./frames.ts";
import { Goat2WireError, type makeGoat2Wire } from "./wire.ts";

export type {
  MemoryFileDocument,
  MemoryFileEntry,
  MemoryHistoryRun,
  MemoryStatusSnapshot,
} from "@goat2/contracts-rs";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;
type Input<T extends CommandBody["type"]> = Omit<Extract<CommandBody, { type: T }>, "type">;

export const GOAT2_MEMORY_METHODS = {
  status: "goat2.memory.status",
  listFiles: "goat2.memory.listFiles",
  readFile: "goat2.memory.readFile",
  writeFile: "goat2.memory.writeFile",
  search: "goat2.memory.search",
  listHistoryRuns: "goat2.memory.listHistoryRuns",
  effectivePrompt: "goat2.memory.effectivePrompt",
  removeFile: "goat2.memory.removeFile",
  forget: "goat2.memory.forget",
} as const;

// serde skips these false/default fields in MemoryStatusSnapshot, even though ts-rs marks them required.
export function decodeGoat2MemoryStatus(status: MemoryStatusSnapshot): MemoryStatusSnapshot {
  return {
    ...status,
    memoryRootPath: status.memoryRootPath ?? "",
    semantic: status.semantic ?? {
      enabled: false, state: "not_downloaded", modelId: MEMORY_DEFAULT_SEMANTIC_MODEL_ID,
      indexedChunks: 0, staleFiles: 0, ramBytes: 0,
    },
    episodicRetention: status.episodicRetention ?? "90d",
    dreamEnabled: status.dreamEnabled ?? false,
    dreamRequireL1Approval: status.dreamRequireL1Approval ?? false,
    dreamPendingSessions: status.dreamPendingSessions ?? 0,
    hasGitDir: status.hasGitDir ?? false,
  };
}

export function subscribeGoat2Memory(wire: Wire) {
  return wire.subscribe({ type: "subscribe_memory" }).pipe(
    Stream.filter((frame) => frame.type === "memory_status"),
    Stream.map((frame) => decodeGoat2MemoryStatus(frame.status)),
  );
}

function command<K extends keyof CommandValue>(wire: Wire, body: CommandBody, key: K) {
  return wire.command(body).pipe(Effect.flatMap((value) => {
    const result = value?.[key];
    const isList = key === "memoryFiles" || key === "memoryHistoryRuns";
    const valid = isList ? Array.isArray(result) : result !== null && typeof result === "object" && !Array.isArray(result);
    return !valid
      ? Effect.fail(new Goat2WireError({ message: `Host did not return ${String(key)}` }))
      : Effect.succeed(result as NonNullable<CommandValue[K]>);
  }));
}

export function listGoat2MemoryFiles(wire: Wire, input: Input<"memory_list_files"> = {}) {
  return command(wire, { ...input, type: "memory_list_files" }, "memoryFiles");
}
export function readGoat2MemoryFile(wire: Wire, input: Input<"memory_read_file">) {
  return command(wire, { ...input, type: "memory_read_file" }, "memoryFile");
}
export function writeGoat2MemoryFile(wire: Wire, input: Input<"memory_write_file">) {
  return command(wire, { ...input, type: "memory_write_file" }, "memoryEdit");
}
export function searchGoat2Memory(wire: Wire, input: Input<"memory_search">) {
  return command(wire, { ...input, type: "memory_search" }, "memorySearch");
}
export function listGoat2MemoryHistoryRuns(wire: Wire, input: Input<"memory_list_history_runs"> = {}) {
  return command(wire, { ...input, type: "memory_list_history_runs" }, "memoryHistoryRuns");
}
export function getGoat2MemoryEffectivePrompt(wire: Wire, input: Input<"memory_effective_prompt"> = {}) {
  return command(wire, { ...input, type: "memory_effective_prompt" }, "memoryEffectivePrompt");
}
export function removeGoat2MemoryFile(wire: Wire, input: Input<"memory_remove_file">) {
  return command(wire, { ...input, type: "memory_remove_file" }, "memoryRemove");
}
export function forgetGoat2Memory(wire: Wire, input: Input<"memory_forget">) {
  return command(wire, { ...input, type: "memory_forget" }, "memoryForget");
}

export interface Goat2MemoryClient {
  [GOAT2_MEMORY_METHODS.status](): ReturnType<typeof subscribeGoat2Memory>;
  [GOAT2_MEMORY_METHODS.listFiles](input?: Input<"memory_list_files">): ReturnType<typeof listGoat2MemoryFiles>;
  [GOAT2_MEMORY_METHODS.readFile](input: Input<"memory_read_file">): ReturnType<typeof readGoat2MemoryFile>;
  [GOAT2_MEMORY_METHODS.writeFile](input: Input<"memory_write_file">): ReturnType<typeof writeGoat2MemoryFile>;
  [GOAT2_MEMORY_METHODS.search](input: Input<"memory_search">): ReturnType<typeof searchGoat2Memory>;
  [GOAT2_MEMORY_METHODS.listHistoryRuns](input?: Input<"memory_list_history_runs">): ReturnType<typeof listGoat2MemoryHistoryRuns>;
  [GOAT2_MEMORY_METHODS.effectivePrompt](input?: Input<"memory_effective_prompt">): ReturnType<typeof getGoat2MemoryEffectivePrompt>;
  [GOAT2_MEMORY_METHODS.removeFile](input: Input<"memory_remove_file">): ReturnType<typeof removeGoat2MemoryFile>;
  [GOAT2_MEMORY_METHODS.forget](input: Input<"memory_forget">): ReturnType<typeof forgetGoat2Memory>;
}

export const registerGoat2MemoryMethods = () => ({
  [GOAT2_MEMORY_METHODS.status]: (wire: Wire) => subscribeGoat2Memory(wire),
  [GOAT2_MEMORY_METHODS.listFiles]: (wire: Wire, input: unknown) => listGoat2MemoryFiles(wire, input as Input<"memory_list_files"> | undefined),
  [GOAT2_MEMORY_METHODS.readFile]: (wire: Wire, input: unknown) => readGoat2MemoryFile(wire, input as Input<"memory_read_file">),
  [GOAT2_MEMORY_METHODS.writeFile]: (wire: Wire, input: unknown) => writeGoat2MemoryFile(wire, input as Input<"memory_write_file">),
  [GOAT2_MEMORY_METHODS.search]: (wire: Wire, input: unknown) => searchGoat2Memory(wire, input as Input<"memory_search">),
  [GOAT2_MEMORY_METHODS.listHistoryRuns]: (wire: Wire, input: unknown) => listGoat2MemoryHistoryRuns(wire, input as Input<"memory_list_history_runs"> | undefined),
  [GOAT2_MEMORY_METHODS.effectivePrompt]: (wire: Wire, input: unknown) => getGoat2MemoryEffectivePrompt(wire, input as Input<"memory_effective_prompt"> | undefined),
  [GOAT2_MEMORY_METHODS.removeFile]: (wire: Wire, input: unknown) => removeGoat2MemoryFile(wire, input as Input<"memory_remove_file">),
  [GOAT2_MEMORY_METHODS.forget]: (wire: Wire, input: unknown) => forgetGoat2Memory(wire, input as Input<"memory_forget">),
});
