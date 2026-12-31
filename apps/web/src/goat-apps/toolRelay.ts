// M0 Contract 2.3 — Level 1 Live Tool Relay between the host and mounted GOAT App iframes.
// Routes host `app_tool_call` events down the mounted app's MessageChannel port as `goat.tool.call`,
// and submits `goat.tool.result` replies back to the host via `apps.tool_result`.
import type { AppToolCallEvent, AppToolResultPayload } from "./types.ts";

export interface ToolResultMessage {
  readonly type: "goat.tool.result";
  readonly callId: string;
  readonly ok: boolean;
  readonly value?: unknown;
  readonly code?: string | undefined;
  readonly message?: string | undefined;
}

export type ToolResultSubmitter = (result: AppToolResultPayload) => void | Promise<unknown>;

export function readToolResultMessage(data: unknown): ToolResultMessage | null {
  if (!data || typeof data !== "object") return null;
  const m = data as Record<string, unknown>;
  if (m.type !== "goat.tool.result" || typeof m.callId !== "string" || m.callId.trim().length === 0) {
    return null;
  }
  if (typeof m.ok !== "boolean") return null;
  const code = typeof m.code === "string" && m.code.length > 0 ? m.code : undefined;
  const message = typeof m.message === "string" && m.message.length > 0 ? m.message : undefined;
  return {
    type: "goat.tool.result",
    callId: m.callId,
    ok: m.ok,
    ...(m.value !== undefined ? { value: m.value } : {}),
    ...(code !== undefined ? { code } : {}),
    ...(message !== undefined ? { message } : {}),
  };
}

export function readHostAppToolCall(data: unknown): AppToolCallEvent | null {
  if (!data || typeof data !== "object") return null;
  const ev = data as Record<string, unknown>;
  if (ev.type !== "app_tool_call") return null;
  if (typeof ev.callId !== "string" || ev.callId.trim().length === 0) return null;
  if (typeof ev.appId !== "string" || ev.appId.trim().length === 0) return null;
  if (typeof ev.tool !== "string" || ev.tool.trim().length === 0) return null;
  const args =
    ev.args && typeof ev.args === "object" && !Array.isArray(ev.args)
      ? (ev.args as Record<string, unknown>)
      : {};
  return {
    type: "app_tool_call",
    callId: ev.callId,
    appId: ev.appId,
    tool: ev.tool,
    args,
  };
}

interface MountedFrameEntry {
  readonly appId: string;
  readonly port: MessagePort;
  readonly pendingCallIds: Set<string>;
}

export class GoatAppToolRelay {
  private readonly mountedByAppId = new Map<string, MountedFrameEntry>();
  private readonly pendingSubmitters = new Map<string, ToolResultSubmitter>();

  registerFrame(appId: string, port: MessagePort): () => void {
    const entry: MountedFrameEntry = { appId, port, pendingCallIds: new Set() };
    this.mountedByAppId.set(appId, entry);
    return () => {
      if (this.mountedByAppId.get(appId) === entry) {
        this.mountedByAppId.delete(appId);
      }
      for (const callId of entry.pendingCallIds) {
        const submit = this.pendingSubmitters.get(callId);
        this.pendingSubmitters.delete(callId);
        if (submit) {
          void Promise.resolve(
            submit({
              callId,
              ok: false,
              code: "app_closed",
              message: "App frame closed before tool call completed",
            }),
          );
        }
      }
      entry.pendingCallIds.clear();
    };
  }

  hasMountedFrame(appId: string): boolean {
    return this.mountedByAppId.has(appId);
  }

  async dispatchToolCall(
    event: AppToolCallEvent,
    submitResult: ToolResultSubmitter,
  ): Promise<void> {
    const mounted = this.mountedByAppId.get(event.appId);
    if (!mounted) {
      await submitResult({
        callId: event.callId,
        ok: false,
        code: "app_not_open",
        message: "App frame is not open",
      });
      return;
    }
    mounted.pendingCallIds.add(event.callId);
    this.pendingSubmitters.set(event.callId, submitResult);
    mounted.port.postMessage({
      type: "goat.tool.call",
      callId: event.callId,
      name: event.tool,
      args: event.args,
    });
  }

  handleToolResult(
    appId: string,
    result: ToolResultMessage,
    fallbackSubmitter?: ToolResultSubmitter,
  ): void {
    const mounted = this.mountedByAppId.get(appId);
    mounted?.pendingCallIds.delete(result.callId);
    const submit = this.pendingSubmitters.get(result.callId) ?? fallbackSubmitter;
    this.pendingSubmitters.delete(result.callId);
    if (!submit) return;
    void Promise.resolve(
      submit({
        callId: result.callId,
        ok: result.ok,
        ...(result.value !== undefined ? { value: result.value } : {}),
        ...(result.code !== undefined ? { code: result.code } : {}),
        ...(result.message !== undefined ? { message: result.message } : {}),
      }),
    );
  }

  resetForTest(): void {
    this.mountedByAppId.clear();
    this.pendingSubmitters.clear();
  }
}

export const sharedGoatAppToolRelay = new GoatAppToolRelay();
