// Another machine's projects (subscribe_projects with machine, #4631 relay; host status remoteProjects): the HostClient
// side of a remote thread's project scripts. One subscription per machine, sent only on a host that routes it, with an
// honest state when the connected host or the owning machine is older.
import { describe, expect, it } from "vitest";
import type { MachineRef } from "@goat2/contracts-rs";
import { HostClient } from "./client.ts";
import { memoryStorage } from "./outbox.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";
import type { ConnectionState, Transport } from "./transport.ts";

class ScriptedTransport implements Transport {
  state: ConnectionState = "connecting";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(f: HostFrame) => void>();
  private stateCbs = new Set<(s: ConnectionState) => void>();
  send(frame: ClientFrame) { this.sent.push(frame); }
  onFrame(cb: (f: HostFrame) => void) { this.frameCbs.add(cb); return () => { this.frameCbs.delete(cb); }; }
  onState(cb: (s: ConnectionState) => void) { this.stateCbs.add(cb); return () => { this.stateCbs.delete(cb); }; }
  open() { this.state = "open"; for (const cb of this.stateCbs) cb("open"); }
  emit(frame: HostFrame) { for (const cb of this.frameCbs) cb(frame); }
  close() { this.state = "closed"; for (const cb of this.stateCbs) cb("closed"); }
}

const STUDIO: MachineRef = { nodeId: "peer-studio", name: "Studio Mac" };
const at = "2026-12-09T00:00:00Z";
const project = (id: string, scripts: Array<{ id: string; name: string; command: string }> = []) => ({
  id, title: id, workspaceRoot: "/srv/" + id, defaultModelSelection: null,
  scripts: scripts.map((s) => ({ ...s, icon: "play" as const, runOnWorktreeCreate: false })),
  createdAt: at, updatedAt: at, deletedAt: null,
});

function setup() {
  const transport = new ScriptedTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
  transport.open();
  const projectSubs = () => transport.sent.filter((f): f is Extract<ClientFrame, { type: "subscribe_projects" }> => f.type === "subscribe_projects");
  const hostStatus = (extra: Record<string, unknown>) => {
    const sub = transport.sent.filter((f) => f.type === "subscribe_host_status").at(-1) as { subId: string } | undefined;
    if (!sub) throw new Error("no host status subscription");
    transport.emit({
      type: "host_status", subId: sub.subId,
      pressure: { level: "ok", since: at, reasons: [], loadPerCore: null, eventLoopDelayMs: null },
      disk: { level: "ok", since: at, availableBytes: 0, totalBytes: 0 },
      admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null },
      ...extra,
    } as unknown as HostFrame);
  };
  return { transport, client, projectSubs, hostStatus };
}

describe("another machine's projects (watchProjects with machine)", () => {
  it("subscribes once per machine with machine after host_status.remoteProjects, follows the owner's list and unsubscribes with the last watcher", () => {
    const { transport, client, projectSubs, hostStatus } = setup();
    const seen: unknown[] = [];
    const other: unknown[] = [];
    const stop = client.watchProjects((feed) => seen.push(feed), STUDIO);
    const stopOther = client.watchProjects((feed) => other.push(feed), STUDIO);
    // No status yet: nothing is sent (an older host would drop machine and answer with its own list).
    expect(projectSubs()).toEqual([]);
    hostStatus({ remoteProjects: true });
    expect(projectSubs()).toEqual([{ type: "subscribe_projects", subId: expect.any(String), machine: STUDIO }]);
    const subId = projectSubs()[0]!.subId;
    transport.emit({ type: "projects", subId, projects: [project("web", [{ id: "dev", name: "Dev server", command: "pnpm dev" }])] });
    expect(seen.at(-1)).toMatchObject({ state: "live", unavailable: null, projects: [{ id: "web", scripts: [{ name: "Dev server" }] }] });
    expect(other.at(-1)).toEqual(seen.at(-1));
    // The owner's list changed: the feed follows.
    transport.emit({ type: "projects", subId, projects: [project("web", [{ id: "dev", name: "Dev server", command: "pnpm dev" }, { id: "test", name: "Test", command: "pnpm test" }])] });
    expect((seen.at(-1) as { projects: Array<{ scripts: unknown[] }> }).projects[0]!.scripts).toHaveLength(2);
    // The local projects feed is a different subscription and never sees the owner's list.
    const local: unknown[] = [];
    const stopLocal = client.watchProjects((feed) => local.push(feed));
    expect(projectSubs().filter((f) => f.machine === undefined)).toHaveLength(1);
    expect(local.every((feed) => (feed as { projects: unknown[] }).projects.length === 0)).toBe(true);
    stopLocal();
    stopOther();
    expect(transport.sent.filter((f) => f.type === "unsubscribe" && f.subId === subId)).toEqual([]);
    stop();
    expect(transport.sent.filter((f) => f.type === "unsubscribe" && f.subId === subId)).toHaveLength(1);
    expect(projectSubs().filter((f) => f.machine !== undefined)).toHaveLength(1);
  });

  it("on a connected host without remoteProjects sends nothing and says the host must be updated", () => {
    const { client, projectSubs, hostStatus } = setup();
    const seen: Array<{ state: string; unavailable: string | null; projects: unknown[] }> = [];
    const stop = client.watchProjects((feed) => seen.push(feed as never), STUDIO);
    hostStatus({});
    expect(projectSubs()).toEqual([]);
    expect(seen.at(-1)).toEqual({ state: "host_outdated", projects: [], unavailable: "Update GOAT 2 on the connected host to show the project scripts of Studio Mac." });
    stop();
  });

  it("an older owning machine (remote_outdated) ends the feed with the host's reason until the next connection", () => {
    const { transport, client, projectSubs, hostStatus } = setup();
    const seen: Array<{ state: string; unavailable: string | null; projects: unknown[] }> = [];
    const stop = client.watchProjects((feed) => seen.push(feed as never), STUDIO);
    hostStatus({ remoteProjects: true });
    const subId = projectSubs()[0]!.subId;
    const reason = "Studio Mac runs an older GOAT 2 that cannot show its projects on another machine; update it from Fleet";
    transport.emit({ type: "error", subId, code: "remote_outdated", message: reason });
    expect(seen.at(-1)).toEqual({ state: "outdated", projects: [], unavailable: reason });
    // Another host_status on the same connection does not retry the refused feed.
    hostStatus({ remoteProjects: true });
    expect(projectSubs()).toHaveLength(1);
    // A new connection asks again once its host_status says the host still routes it.
    transport.close();
    transport.open();
    expect(projectSubs()).toHaveLength(1);
    hostStatus({ remoteProjects: true });
    expect(projectSubs()).toHaveLength(2);
    expect(projectSubs()[1]).toMatchObject({ machine: STUDIO });
    transport.emit({ type: "projects", subId: projectSubs()[1]!.subId, projects: [project("web")] });
    expect(seen.at(-1)).toMatchObject({ state: "live", unavailable: null });
    stop();
  });

  it("any other refusal reads as refused with its message", () => {
    const { transport, client, projectSubs, hostStatus } = setup();
    const seen: Array<{ state: string; unavailable: string | null }> = [];
    const stop = client.watchProjects((feed) => seen.push(feed as never), STUDIO);
    hostStatus({ remoteProjects: true });
    transport.emit({ type: "error", subId: projectSubs()[0]!.subId, code: "remote_unreachable", message: "Studio Mac is not reachable" });
    expect(seen.at(-1)).toMatchObject({ state: "refused", unavailable: "Studio Mac is not reachable" });
    stop();
  });
});

