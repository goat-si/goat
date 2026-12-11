// The session's memory commands and feed; the method names and the status decode are @goat2/client/memory.
import type { CommandValue } from "@goat2/contracts-rs";
import { GOAT2_MEMORY_METHODS, GOAT2_SESSION_METHODS, decodeGoat2MemoryStatus } from "@goat2/client/memory";
import * as Effect from "effect/Effect";
import * as Stream from "effect/Stream";
import type { CommandBody } from "./frames.ts";
import { Goat2WireError, type makeGoat2Wire } from "./wire.ts";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;
type Input<T extends CommandBody["type"]> = Omit<Extract<CommandBody, { type: T }>, "type">;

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

export function listGoat2MemoryExternalSources(wire: Wire) {
  return command(wire, { type: "memory_external_sources" }, "memoryExternalSources");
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
export function resetGoat2BotMemory(wire: Wire, input: Input<"reset_bot_memory">) {
  return command(wire, { ...input, type: "reset_bot_memory" }, "botMemoryReset");
}
export function clearGoat2Session(wire: Wire, input: Input<"clear_session">) {
  return command(wire, { ...input, type: "clear_session" }, "sessionCleared");
}

export interface Goat2MemoryClient {
  "goat2.memory.externalSources"(): ReturnType<typeof listGoat2MemoryExternalSources>;
  [GOAT2_MEMORY_METHODS.status](): ReturnType<typeof subscribeGoat2Memory>;
  [GOAT2_MEMORY_METHODS.listFiles](input?: Input<"memory_list_files">): ReturnType<typeof listGoat2MemoryFiles>;
  [GOAT2_MEMORY_METHODS.readFile](input: Input<"memory_read_file">): ReturnType<typeof readGoat2MemoryFile>;
  [GOAT2_MEMORY_METHODS.writeFile](input: Input<"memory_write_file">): ReturnType<typeof writeGoat2MemoryFile>;
  [GOAT2_MEMORY_METHODS.search](input: Input<"memory_search">): ReturnType<typeof searchGoat2Memory>;
  [GOAT2_MEMORY_METHODS.listHistoryRuns](input?: Input<"memory_list_history_runs">): ReturnType<typeof listGoat2MemoryHistoryRuns>;
  [GOAT2_MEMORY_METHODS.effectivePrompt](input?: Input<"memory_effective_prompt">): ReturnType<typeof getGoat2MemoryEffectivePrompt>;
  [GOAT2_MEMORY_METHODS.removeFile](input: Input<"memory_remove_file">): ReturnType<typeof removeGoat2MemoryFile>;
  [GOAT2_MEMORY_METHODS.forget](input: Input<"memory_forget">): ReturnType<typeof forgetGoat2Memory>;
  [GOAT2_MEMORY_METHODS.resetBotMemory](input: Input<"reset_bot_memory">): ReturnType<typeof resetGoat2BotMemory>;
}

export interface Goat2SessionClient {
  [GOAT2_SESSION_METHODS.clearSession](input: Input<"clear_session">): ReturnType<typeof clearGoat2Session>;
}

export const registerGoat2MemoryMethods = () => ({
  "goat2.memory.externalSources": (wire: Wire) => listGoat2MemoryExternalSources(wire),
  [GOAT2_MEMORY_METHODS.status]: (wire: Wire) => subscribeGoat2Memory(wire),
  [GOAT2_MEMORY_METHODS.listFiles]: (wire: Wire, input: unknown) => listGoat2MemoryFiles(wire, input as Input<"memory_list_files"> | undefined),
  [GOAT2_MEMORY_METHODS.readFile]: (wire: Wire, input: unknown) => readGoat2MemoryFile(wire, input as Input<"memory_read_file">),
  [GOAT2_MEMORY_METHODS.writeFile]: (wire: Wire, input: unknown) => writeGoat2MemoryFile(wire, input as Input<"memory_write_file">),
  [GOAT2_MEMORY_METHODS.search]: (wire: Wire, input: unknown) => searchGoat2Memory(wire, input as Input<"memory_search">),
  [GOAT2_MEMORY_METHODS.listHistoryRuns]: (wire: Wire, input: unknown) => listGoat2MemoryHistoryRuns(wire, input as Input<"memory_list_history_runs"> | undefined),
  [GOAT2_MEMORY_METHODS.effectivePrompt]: (wire: Wire, input: unknown) => getGoat2MemoryEffectivePrompt(wire, input as Input<"memory_effective_prompt"> | undefined),
  [GOAT2_MEMORY_METHODS.removeFile]: (wire: Wire, input: unknown) => removeGoat2MemoryFile(wire, input as Input<"memory_remove_file">),
  [GOAT2_MEMORY_METHODS.forget]: (wire: Wire, input: unknown) => forgetGoat2Memory(wire, input as Input<"memory_forget">),
  [GOAT2_MEMORY_METHODS.resetBotMemory]: (wire: Wire, input: unknown) => resetGoat2BotMemory(wire, input as Input<"reset_bot_memory">),
});

export const registerGoat2SessionMethods = () => ({
  [GOAT2_SESSION_METHODS.clearSession]: (wire: Wire, input: unknown) => clearGoat2Session(wire, input as Input<"clear_session">),
});
