// GOAT 1 CuaGrantSteps.tsx:27-80 @ 916b5ccc1b2: refresh only while visible and mounted.
import type { ClientFrame, HostFrame } from "./wire.ts";
import type { CommandBody, CommandResult } from "./wire.ts";

export interface ComputerUsePermissions {
  platform: string;
  state: "ready" | "permission_missing" | "identity_unverified" | "driver_unavailable";
  accessibility: "granted" | "missing" | "unknown";
  screenRecording: "granted" | "missing" | "unknown";
  nextStep: string | null;
  panes: { accessibility: { url: string; name: string }; screenRecording: { url: string; name: string } };
  checkedAt: string;
}

type Command = (body: CommandBody) => Promise<CommandResult>;
/** The flag and result field are the pending P3-U integration seam, absent from current host contracts. */
export async function readComputerUsePermissions(enabled: boolean, command: Command): Promise<ComputerUsePermissions | null> {
  if (!enabled) return null;
  const result = await command({ type: "computer_use_permissions" } as unknown as CommandBody);
  if (!result.ok) throw new Error(result.error?.message ?? "Could not check permissions.");
  const value = (result.value as unknown as { computerUsePermissions?: ComputerUsePermissions } | undefined)?.computerUsePermissions;
  if (!value || !["granted", "missing", "unknown"].includes(value.accessibility) || !["granted", "missing", "unknown"].includes(value.screenRecording)) throw new Error("Invalid permissions response.");
  return value;
}

/** A status subscription owned by the open Permissions page; reconnects reset the capability. */
export class PermissionsCapabilityFeed {
  private watchers = new Set<(enabled: boolean) => void>();
  private subId: string | null = null;
  private open = false;
  private enabled = false;
  private readonly send: (frame: ClientFrame) => void;
  private readonly nextId: () => string;
  private readonly field: "computerUsePermissions" | "keepAwakeWhileAgentsWork";
  constructor(send: (frame: ClientFrame) => void, nextId: () => string, field: "computerUsePermissions" | "keepAwakeWhileAgentsWork" = "computerUsePermissions") { this.send = send; this.nextId = nextId; this.field = field; }
  watch(cb: (enabled: boolean) => void): () => void {
    this.watchers.add(cb);
    cb(this.enabled);
    if (this.watchers.size === 1 && this.open) this.subscribe();
    return () => {
      this.watchers.delete(cb);
      if (this.watchers.size === 0) {
        if (this.subId && this.open) this.send({ type: "unsubscribe", subId: this.subId });
        this.subId = null;
        this.enabled = false;
      }
    };
  }
  onOpen() { this.open = true; this.set(false); if (this.watchers.size) this.subscribe(); }
  onClosed() { this.open = false; this.subId = null; this.set(false); }
  onFrame(frame: HostFrame): boolean {
    if (!this.subId || !("subId" in frame) || frame.subId !== this.subId) return false;
    if (frame.type === "host_status") this.set((frame as typeof frame & { computerUsePermissions?: boolean; keepAwakeWhileAgentsWork?: boolean })[this.field] === true);
    else if (frame.type === "error") this.set(false);
    return true;
  }
  private subscribe() { this.subId = this.nextId(); this.send({ type: "subscribe_host_status", subId: this.subId }); }
  private set(enabled: boolean) { this.enabled = enabled; for (const cb of this.watchers) cb(enabled); }
}
