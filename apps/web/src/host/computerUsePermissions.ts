// GOAT 1 CuaGrantSteps.tsx:27-80 @ 916b5ccc1b2: refresh only while visible and mounted.
import type { ClientFrame, HostFrame } from "./wire.ts";
import type { CommandBody, CommandResult } from "./wire.ts";

// Replace this interface with the generated ComputerUsePermissions type when C5-38 lands.
export interface ComputerUsePermissions {
  platform: string;
  state: string;
  accessibility: string;
  screenRecording: string;
  nextStep: string | null;
  panes: { accessibility: { url: string; name: string }; screenRecording: { url: string; name: string } };
  checkedAt: number;
}

type Command = (body: CommandBody) => Promise<CommandResult>;
/** The flag and result field are the pending P3-U integration seam, absent from current host contracts. */
export async function readComputerUsePermissions(enabled: boolean, command: Command): Promise<ComputerUsePermissions | null> {
  if (!enabled) return null;
  const result = await command({ type: "computer_use_permissions" } as unknown as CommandBody);
  if (!result.ok) throw new Error(result.error?.message ?? "Could not check permissions.");
  const value = (result.value as { computerUsePermissions?: unknown } | undefined)?.computerUsePermissions;
  const record = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v);
  const pane = (v: unknown) => record(v) && typeof v.url === "string" && v.url.length > 0 && typeof v.name === "string" && v.name.length > 0;
  const field = !record(value) ? "computerUsePermissions"
    : typeof value.platform !== "string" ? "platform"
    : typeof value.state !== "string" ? "state"
    : typeof value.accessibility !== "string" ? "accessibility"
    : typeof value.screenRecording !== "string" ? "screenRecording"
    : !(value.nextStep === null || typeof value.nextStep === "string") ? "nextStep"
    : !record(value.panes) ? "panes"
    : !pane(value.panes.accessibility) ? "panes.accessibility"
    : !pane(value.panes.screenRecording) ? "panes.screenRecording"
    : typeof value.checkedAt !== "number" || !Number.isSafeInteger(value.checkedAt) || value.checkedAt < 0 ? "checkedAt" : null;
  if (field) {
    console.error(`Invalid computer-use permissions response: ${field}`, result.reqId ? { reqId: result.reqId } : undefined);
    return null;
  }
  return value as unknown as ComputerUsePermissions;
}

/** A shared status subscription owned by its active watchers; reconnects reset the capability. */
export class HostCapabilityFeed {
  private watchers = new Map<(enabled: boolean | null) => void, "computerUsePermissions" | "keepAwakeWhileAgentsWork">();
  private subId: string | null = null;
  private open = false;
  private enabled: Record<"computerUsePermissions" | "keepAwakeWhileAgentsWork", boolean | null> = { computerUsePermissions: null, keepAwakeWhileAgentsWork: null };
  private readonly send: (frame: ClientFrame) => void;
  private readonly nextId: () => string;
  constructor(send: (frame: ClientFrame) => void, nextId: () => string) { this.send = send; this.nextId = nextId; }
  watch(cb: (enabled: boolean | null) => void, field: "computerUsePermissions" | "keepAwakeWhileAgentsWork" = "computerUsePermissions"): () => void {
    this.watchers.set(cb, field);
    cb(this.enabled[field]);
    if (this.watchers.size === 1 && this.open) this.subscribe();
    return () => {
      this.watchers.delete(cb);
      if (this.watchers.size === 0) {
        if (this.subId && this.open) this.send({ type: "unsubscribe", subId: this.subId });
        this.subId = null;
        this.enabled = { computerUsePermissions: null, keepAwakeWhileAgentsWork: null };
      }
    };
  }
  onOpen() { this.open = true; this.set(null); if (this.watchers.size) this.subscribe(); }
  onClosed() { this.open = false; this.subId = null; this.set(null); }
  onFrame(frame: HostFrame): boolean {
    if (!this.subId || !("subId" in frame) || frame.subId !== this.subId) return false;
    if (frame.type === "host_status") this.set(frame as typeof frame & { computerUsePermissions?: boolean; keepAwakeWhileAgentsWork?: boolean });
    else if (frame.type === "error") this.set(null);
    return true;
  }
  private subscribe() { this.subId = this.nextId(); this.send({ type: "subscribe_host_status", subId: this.subId }); }
  private set(value: null | { computerUsePermissions?: boolean; keepAwakeWhileAgentsWork?: boolean }) {
    this.enabled = { computerUsePermissions: value === null ? null : value.computerUsePermissions === true, keepAwakeWhileAgentsWork: value === null ? null : value.keepAwakeWhileAgentsWork === true };
    for (const [cb, field] of this.watchers) cb(this.enabled[field]);
  }
}
