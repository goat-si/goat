// The project servers of the demo host (project_server_*), with the answers goat2-host gives (?demo=project-servers and the tests).
import type { ProjectServer } from "@goat2/contracts-rs";
import type { CommandError, CommandResult } from "../wire.ts";
import type { FakeCommandFrame } from "./types.ts";

type Answer = Omit<CommandResult, "reqId">;

const refuse = (reason: string, message: string, code: CommandError["code"] = "failed_precondition"): Answer =>
  ({ type: "command_result", ok: false, error: { code, reason, message, retryable: false } });
/** The host sends the last 64 KiB. */
const LOG_TAIL_CHARS = 64 * 1024;
const isActive = (server: ProjectServer) => server.status === "running" || server.status === "starting";

export const fakeProjectServer = (serverId: string, more: Partial<ProjectServer> = {}): ProjectServer => ({
  serverId, projectId: "api-server", name: serverId, url: "http://127.0.0.1:19001/", status: "running", command: "npm run dev", cwd: "/work/app",
  port: 19001, keepRunning: false, lastUsedAtMs: Date.now(), ...more,
});

export function demoProjectServers(now = Date.now()): ProjectServer[] {
  const minutes = (count: number) => now - count * 60_000;
  return [
    fakeProjectServer("srv-web", { name: "web", command: "pnpm --filter web dev -- --port 19001", keepRunning: true, lastUsedAtMs: minutes(4), rssBytes: 312 << 20 }),
    fakeProjectServer("srv-api", { name: "api", url: "http://127.0.0.1:19002/", port: 19002, command: "cargo run -p api", lastUsedAtMs: minutes(12), rssBytes: 96 << 20 }),
    fakeProjectServer("srv-docs", { name: "docs", url: "http://127.0.0.1:19003/", port: 19003, status: "starting", command: "pnpm docs:dev", lastUsedAtMs: minutes(0) }),
    fakeProjectServer("srv-storybook", { name: "storybook", url: "http://127.0.0.1:19004/", port: 19004, status: "crashed", command: "pnpm storybook", lastUsedAtMs: minutes(38), exitCode: 1, exitReason: "exited" }),
    fakeProjectServer("srv-preview", { name: "preview", url: "http://127.0.0.1:19005/", port: 19005, status: "stopped", command: "pnpm preview", lastUsedAtMs: minutes(190), exitReason: "idle_timeout" }),
  ];
}

export class FakeProjectServers {
  readonly seen: FakeCommandFrame[] = [];
  servers: ProjectServer[];
  logs: Record<string, string> = {};
  /** The next command of a type, or project_server_action of an action, is refused with this. */
  refusals: Record<string, { readonly reason: string; readonly message: string; readonly code?: CommandError["code"] }> = {};
  constructor(servers: ProjectServer[] = demoProjectServers()) {
    this.servers = servers;
    for (const { serverId, name, url } of servers) {
      this.logs[serverId] = "> " + name + "\n\n" + Array.from({ length: 60 }, (_, line) => "\u001b[2m10:" + String(line).padStart(2, "0") + "\u001b[0m GET /assets/" + line + ".js 200\n").join("") + "Listening on " + url + "\n";
    }
  }

  write(serverId: string, text: string): void { this.logs[serverId] = (this.logs[serverId] ?? "") + text; }

  private change(serverId: string, change: Partial<ProjectServer>): Answer {
    const servers = this.servers.map((server) => (server.serverId === serverId ? { ...server, ...change } : server));
    this.servers = servers;
    return this.reply(servers.filter((server) => server.serverId === serverId));
  }
  private reply(servers: ProjectServer[], logs?: string): Answer {
    return { type: "command_result", ok: true, value: { projectServers: { servers, ...(logs === undefined ? {} : { logs }) } } };
  }
  private stopped(server: ProjectServer): ProjectServer {
    const { rssBytes: _rssBytes, ...rest } = server;
    return { ...rest, status: "stopped", exitReason: "stopped" };
  }

  /** null: not a frame of this scene. */
  answer(frame: FakeCommandFrame): Answer | null {
    if (!frame.type.startsWith("project_server_")) return null;
    this.seen.push(frame);
    const refusedAs = frame.type === "project_server_action" ? frame.action : frame.type;
    const refusal = this.refusals[refusedAs];
    if (refusal) {
      delete this.refusals[refusedAs];
      return refuse(refusal.reason, refusal.message, refusal.code);
    }
    if (frame.type === "project_server_list") return this.reply(this.servers.filter((server) => frame.projectId === undefined || server.projectId === frame.projectId));
    if (frame.type === "project_server_stop_all") {
      const all = this.servers.filter((server) => isActive(server) && (frame.projectId === undefined || server.projectId === frame.projectId)).map((server) => this.stopped(server));
      this.servers = this.servers.map((server) => all.find((ended) => ended.serverId === server.serverId) ?? server);
      return this.reply(all);
    }
    if (frame.type !== "project_server_logs" && frame.type !== "project_server_action" && frame.type !== "project_server_set_keep_running") return null;
    const server = this.servers.find((known) => known.serverId === frame.serverId);
    if (!server) return refuse("not_found", "This project has no such server.", "not_found");
    if (frame.type === "project_server_logs") return { ...this.change(server.serverId, { lastUsedAtMs: Date.now() }), ...this.reply([{ ...server, lastUsedAtMs: Date.now() }], (this.logs[server.serverId] ?? "").slice(-LOG_TAIL_CHARS)) };
    if (frame.type === "project_server_set_keep_running") return this.change(server.serverId, { keepRunning: frame.keepRunning, lastUsedAtMs: Date.now() });
    switch (frame.action) {
      case "open":
        return isActive(server) ? this.change(server.serverId, { lastUsedAtMs: Date.now() }) : refuse("not_running", "The server does not run. Restart it, or read its logs.");
      case "restart": {
        const { exitCode: _exitCode, exitReason: _exitReason, ...rest } = server;
        this.servers = this.servers.map((known) => (known === server ? { ...rest, status: "running", lastUsedAtMs: Date.now() } : known));
        return this.change(server.serverId, {});
      }
      case "stop":
        this.servers = this.servers.map((known) => (known === server && isActive(server) ? this.stopped(server) : known));
        return this.change(server.serverId, {});
      case "remove":
        this.servers = this.servers.filter((known) => known !== server);
        return this.reply([]);
    }
  }
}
