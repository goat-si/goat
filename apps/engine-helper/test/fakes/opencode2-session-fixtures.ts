// Shared turn settings and host stand-in for the OpenCode 2 session tests (opencode2-session*.test.ts).
import type { EngineEvent, InitializeParams, TurnSettings } from "../../src/protocol.ts";

export const modelSelection = { instanceId: "opencode", model: "test/model" };
export const settings: TurnSettings = { modelSelection, runtimeMode: "full-access" };
export const params: InitializeParams = { protocol: 1, engine: "opencode", threadId: "thread-v2", cwd: "/tmp", resume: null, modelSelection, runtimeMode: "full-access", mcp: null, instructions: null, launch: null };
export const tick = () => new Promise<void>((resolve) => setImmediate(resolve));
export function hostFor(events: EngineEvent[], failures: string[] = []) { return { emit(event: EngineEvent) { events.push(event); }, log() {}, fail(reason: string) { failures.push(reason); }, now: () => "2026-01-01T00:00:00Z" }; }
export const input = (id: string, text: string) => [{ inputId: id, text, attachments: [] }];
