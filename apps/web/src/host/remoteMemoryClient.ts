// Settings > Memory for another machine of the fleet (host_status remoteMemory): the page's memory calls go to that
// machine's memory store over Pen 2. Memory commands and its memory settings carry the machine; any other command the
// page sends (e.g. a bot's memory isolation, which belongs to that machine's bots) is refused here instead of running
// on this host. The status feed subscribes to that machine's memory status (filtered snapshots its host forwards).
import type { ClientFrame, MachineRef } from "@goat2/contracts-rs";
import type { CommandBody, CommandResult } from "./wire.ts";
import type { Transport } from "./transport.ts";
import { MemoryStatusFeedController, type MemoryClientLike, type MemoryStatusFeed } from "./memory.ts";
import { webT } from "../i18n/index.ts";

const REMOTE_MEMORY_COMMAND_TYPES: ReadonlySet<string> = new Set([
  "memory_list_files",
  "memory_read_file",
  "memory_write_file",
  "memory_search",
  "memory_forget",
  "memory_sync_now",
  "memory_compact",
  "memory_rebuild_index",
  "memory_external_sources",
  "memory_external_source_add",
  "memory_external_source_refresh",
  "memory_external_source_remove",
  "memory_dream_now",
  "memory_cancel_dream",
  "memory_dream_pending",
  "memory_dream_resolve",
  "memory_list_history_runs",
  "memory_revert_run",
  "memory_remove_file",
  "memory_semantic_action",
  "memory_effective_prompt",
  "reset_bot_memory",
  "update_settings",
]);

let remoteMemorySubCounter = 0;

export class RemoteMemoryClient implements MemoryClientLike {
  private readonly feed: MemoryStatusFeedController;
  private readonly base: MemoryClientLike;
  private readonly transport: Transport;
  readonly machine: MachineRef;
  private stopFrames: (() => void) | null = null;
  private stopState: (() => void) | null = null;

  constructor(base: MemoryClientLike, transport: Transport, machine: MachineRef) {
    this.base = base;
    this.transport = transport;
    this.machine = machine;
    this.feed = new MemoryStatusFeedController(
      (frame) => transport.send(frame.type === "subscribe_memory" ? ({ ...frame, machine } as ClientFrame) : frame),
      () => "remote-memory-" + ++remoteMemorySubCounter,
    );
  }

  command<T extends CommandBody>(body: T, clientRequestId?: string): Promise<CommandResult> {
    if (!REMOTE_MEMORY_COMMAND_TYPES.has(body.type)) {
      return Promise.resolve({
        type: "command_result",
        reqId: "",
        ok: false,
        error: {
          code: "unavailable",
          reason: "not_available",
          message: webT("appError.doneOnMachine", { machine: this.machine.name.trim() || this.machine.nodeId }),
          retryable: false,
        },
      } as CommandResult);
    }
    const scoped = { ...body, machine: this.machine } as unknown as T;
    return clientRequestId === undefined ? this.base.command(scoped) : this.base.command(scoped, clientRequestId);
  }

  watchMemoryStatus(cb: (feed: MemoryStatusFeed) => void): () => void {
    if (!this.stopFrames) {
      this.stopFrames = this.transport.onFrame((frame) => {
        this.feed.onFrame(frame);
      });
      this.stopState = this.transport.onState((state) => {
        if (state === "open") this.feed.onOpen();
        else if (state === "closed") this.feed.onClosed();
        else this.feed.onConnecting();
      });
      if (this.transport.state === "open") this.feed.onOpen();
    }
    return this.feed.watch(cb);
  }

  close(): void {
    this.stopFrames?.();
    this.stopState?.();
    this.stopFrames = null;
    this.stopState = null;
  }
}
