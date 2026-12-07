// Fixtures for SettingsScope.pages.test.tsx: two machines and a transport that answers each machine's settings
// (split out to keep the test file under the 1000-line budget).
import type {
  ClientFrame,
  FleetSnapshot,
  GlobalSkillsInventory,
  HostFrame,
  HostSettings,
  MachineRef,
} from "@goat2/contracts-rs";
import type { ConnectionState, Transport } from "../host/transport.ts";
import { DEFAULT_HOST_SETTINGS } from "./scopedHostSettings.ts";

export const MAC_A: MachineRef = { nodeId: "node-mac-a", name: "Mac A" };
export const MAC_B: MachineRef = { nodeId: "node-mac-b", name: "Mac B" };

export const TWO_MACHINE_FLEET: FleetSnapshot = {
  machines: [
    {
      status: { machine: MAC_A, state: "online", path: null, directRoute: null, lastSeenAt: null },
      cached: false,
    },
    {
      status: {
        machine: MAC_B,
        state: "online",
        path: "direct",
        directRoute: null,
        lastSeenAt: "2026-12-04T00:00:00.000Z",
      },
      cached: false,
    },
  ],
};

/** Mac B's own global skills, as Mac B answers a machine-scoped rescan. */
export const REMOTE_SKILLS: GlobalSkillsInventory = {
  globalSkillsDir: "/Users/b/.goat2/skills",
  skills: [{ name: "goat:mac-b-skill", description: "Only on Mac B", path: "/Users/b/.goat2/skills/mac-b-skill", scope: "global", enabled: true }],
};

export class MultiMachineSettingsTransport implements Transport {
  state: ConnectionState = "open";
  readonly sent: ClientFrame[] = [];
  private stateListeners = new Set<(state: ConnectionState) => void>();
  private frameListeners = new Set<(frame: HostFrame) => void>();
  private localSettings: HostSettings;
  private remoteSettingsData: HostSettings;
  private remoteSettingsCap: boolean;
  private failRemoteWriteMessage: string | null;
  private localSubId: string | null = null;
  private remoteSubId: string | null = null;
  pendingReplies = 0;

  protected scheduleReply(fn: () => void): void {
    this.pendingReplies += 1;
    queueMicrotask(() => {
      try {
        fn();
      } finally {
        this.pendingReplies -= 1;
      }
    });
  }

  constructor(opts: {
    localSettings?: Partial<HostSettings>;
    remoteSettingsData?: Partial<HostSettings>;
    remoteSettingsCap?: boolean;
    failRemoteWriteMessage?: string | null;
  } = {}) {
    this.localSettings = { ...DEFAULT_HOST_SETTINGS, ...(opts.localSettings ?? {}) };
    this.remoteSettingsData = { ...DEFAULT_HOST_SETTINGS, ...(opts.remoteSettingsData ?? {}) };
    this.remoteSettingsCap = opts.remoteSettingsCap ?? true;
    this.failRemoteWriteMessage = opts.failRemoteWriteMessage ?? null;
  }

  send(frame: ClientFrame): void {
    this.sent.push(frame);
    if (frame.type === "subscribe_host_status") {
      this.scheduleReply(() =>
        this.emit({
          type: "host_status",
          subId: frame.subId,
          pressure: { level: "ok", since: "2026-12-04T00:00:00.000Z", reasons: [] },
          disk: { level: "ok", availableBytes: 100_000_000_000, totalBytes: 500_000_000_000 },
          admission: { running: 0, waiting: 0, maxRuns: null },
          remoteSettings: this.remoteSettingsCap,
          remoteSkillsMcp: this.remoteSettingsCap,
          keepAwakeWhileAgentsWork: true,
        } as unknown as HostFrame),
      );
      return;
    }
    if (frame.type === "subscribe_fleet") {
      this.scheduleReply(() =>
        this.emit({ type: "fleet", subId: frame.subId, snapshot: TWO_MACHINE_FLEET }),
      );
      return;
    }
    if (frame.type === "subscribe_settings") {
      if (frame.machine?.nodeId === MAC_B.nodeId) {
        this.remoteSubId = frame.subId;
        this.scheduleReply(() =>
          this.emit({
            type: "settings",
            subId: frame.subId,
            settings: this.remoteSettingsData,
            externalMcpInjectionEnabled: true,
          }),
        );
      } else {
        this.localSubId = frame.subId;
        this.scheduleReply(() =>
          this.emit({
            type: "settings",
            subId: frame.subId,
            settings: this.localSettings,
            externalMcpInjectionEnabled: true,
          }),
        );
      }
      return;
    }
    if (frame.type === "update_settings") {
      const targetRemote = frame.machine?.nodeId === MAC_B.nodeId;
      if (targetRemote && this.failRemoteWriteMessage) {
        this.scheduleReply(() =>
          this.emit({
            type: "command_result",
            reqId: frame.reqId,
            ok: false,
            error: {
              code: "unavailable",
              reason: "remote_unreachable",
              message: this.failRemoteWriteMessage ?? "Mac B refused",
              retryable: true,
            },
          }),
        );
        return;
      }
      const { type: _type, reqId, clientRequestId: _cid, machine: _m, ...patch } = frame;
      if (targetRemote) {
        this.remoteSettingsData = {
          ...this.remoteSettingsData,
          ...(patch as Partial<HostSettings>),
          ...(patch.storageCleanup
            ? {
                storageCleanup: {
                  ...this.remoteSettingsData.storageCleanup,
                  ...(patch.storageCleanup as Partial<HostSettings["storageCleanup"]>),
                },
              }
            : {}),
        };
      } else {
        this.localSettings = {
          ...this.localSettings,
          ...(patch as Partial<HostSettings>),
          ...(patch.storageCleanup
            ? {
                storageCleanup: {
                  ...this.localSettings.storageCleanup,
                  ...(patch.storageCleanup as Partial<HostSettings["storageCleanup"]>),
                },
              }
            : {}),
        };
      }
      const subId = targetRemote ? this.remoteSubId : this.localSubId;
      const nextSettings = targetRemote ? this.remoteSettingsData : this.localSettings;
      this.scheduleReply(() => {
        if (subId) {
          this.emit({
            type: "settings",
            subId,
            settings: nextSettings,
            externalMcpInjectionEnabled: true,
          });
        }
        this.emit({ type: "command_result", reqId, ok: true, value: {} });
      });
      return;
    }
    if (frame.type === "forge_providers") {
      this.scheduleReply(() =>
        this.emit({
          type: "command_result",
          reqId: frame.reqId,
          ok: true,
          value: { forgeProviders: [] },
        }),
      );
      return;
    }
    if (frame.type === "subscribe_storage_cleanup" || frame.type === "subscribe_memory") {
      this.scheduleReply(() =>
        this.emit({
          type: "error",
          subId: frame.subId,
          code: "not_available",
          message: "Not available in test",
        }),
      );
      return;
    }
    if (frame.type === "rescan_global_skills") {
      const remote = frame.machine?.nodeId === MAC_B.nodeId;
      this.scheduleReply(() =>
        this.emit({
          type: "command_result",
          reqId: frame.reqId,
          ok: true,
          value: { globalSkills: remote ? REMOTE_SKILLS : { globalSkillsDir: "/tmp/skills", skills: [] } },
        }),
      );
      return;
    }
    if (frame.type === "upsert_mcp_server" || frame.type === "remove_mcp_server" || frame.type === "remove_global_skill") {
      this.scheduleReply(() =>
        this.emit({
          type: "command_result",
          reqId: frame.reqId,
          ok: true,
          value: frame.type === "remove_global_skill" ? { globalSkills: { ...REMOTE_SKILLS, skills: [] } } : {},
        }),
      );
    }
  }

  onFrame(cb: (frame: HostFrame) => void): () => void {
    this.frameListeners.add(cb);
    return () => {
      this.frameListeners.delete(cb);
    };
  }
  onState(cb: (state: ConnectionState) => void): () => void {
    this.stateListeners.add(cb);
    return () => {
      this.stateListeners.delete(cb);
    };
  }
  close(): void {
    this.state = "closed";
  }
  emit(frame: HostFrame): void {
    for (const cb of [...this.frameListeners]) cb(frame);
  }
}

