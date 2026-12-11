// @vitest-environment jsdom
// Settings > Skills & MCP on another machine of the fleet (R2 remote parity S2): with host_status.remoteSkillsMcp the
// page lists, rescans and removes that machine's global skills and edits its MCP servers there; secret values are
// never typed for it; an older home host keeps the page read-only for that machine.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import type { ClientFrame, FleetSnapshot, HostFrame, MachineRef } from "@goat2/contracts-rs";
import { HostClient } from "./host/client.ts";
import { HostProvider } from "./host/HostProvider.tsx";
import { memoryStorage } from "./host/outbox.ts";
import type { ConnectionState, Transport } from "./host/transport.ts";
import { SETTINGS_INTEGRATIONS_PATH } from "./settings/SettingsMode.tsx";
import { DEFAULT_HOST_SETTINGS } from "./settings/scopedHostSettings.ts";
import { SettingsScopeProvider } from "./settings/settingsScope.tsx";
import { V1I18n } from "./i18n.tsx";
import { useHostSkillsMcpSettings, type HostSkillsMcpState } from "./skillsMcpHost.ts";
import { SkillsMcpSettingsScreen } from "./SkillsMcpSettingsScreen.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const MAC_A: MachineRef = { nodeId: "node-mac-a", name: "Mac A" };
const MAC_B: MachineRef = { nodeId: "node-mac-b", name: "Mac B" };
const FLEET: FleetSnapshot = {
  machines: [
    { status: { machine: MAC_A, state: "online", path: null, directRoute: null, lastSeenAt: null }, cached: false },
    { status: { machine: MAC_B, state: "online", path: "direct", directRoute: null, lastSeenAt: "2026-12-08T00:00:00.000Z" }, cached: false },
  ],
};
const B_SKILLS = {
  globalSkillsDir: "/Users/b/.goat2/skills",
  skills: [{ name: "goat:target-only", path: "/Users/b/.goat2/skills/target-only/SKILL.md", scope: "goat", enabled: true, source: "goat" }],
};
const B_SETTINGS = {
  ...DEFAULT_HOST_SETTINGS,
  mcpServers: {
    linear: { transport: "http", enabled: true, url: "https://mcp.linear.app/sse", headers: { Authorization: { hasValue: true, source: "stored" } } },
  },
};

// The fake host answers in microtasks; a few turns let React and the client settle (no timers).
const flush = async () => { for (let i = 0; i < 20; i += 1) await Promise.resolve(); };

type Answer = (frame: ClientFrame & { reqId: string }) => HostFrame | null;

/** A home host that forwards Skills & MCP (or not) to Mac B and answers each command with `answer`. */
function makeHost(remoteSkillsMcp: boolean, answer: Answer, remoteMcpEdit = false) {
  const frameCbs = new Set<(frame: HostFrame) => void>();
  const stateCbs = new Set<(state: ConnectionState) => void>();
  const sent: ClientFrame[] = [];
  const emit = (frame: HostFrame) => { for (const cb of [...frameCbs]) cb(frame); };
  const transport: Transport = {
    state: "open",
    onFrame(cb) { frameCbs.add(cb); return () => frameCbs.delete(cb); },
    onState(cb) { stateCbs.add(cb); return () => stateCbs.delete(cb); },
    close() { for (const cb of stateCbs) cb("closed"); },
    send(frame: ClientFrame) {
      sent.push(frame);
      if (frame.type === "subscribe_host_status") {
        queueMicrotask(() => emit({
          type: "host_status", subId: frame.subId,
          pressure: { level: "ok", since: "2026-12-08T00:00:00.000Z", reasons: [] },
          disk: { level: "ok", availableBytes: 100_000_000_000, totalBytes: 500_000_000_000 },
          admission: { running: 0, waiting: 0, maxRuns: null },
          remoteSettings: true,
          // Hosts since the composer's remote thread skills; Skills & MCP for a machine came later.
          remoteSkills: true,
          ...(remoteSkillsMcp ? { remoteSkillsMcp: true } : {}),
          ...(remoteMcpEdit ? { remoteMcpEdit: true } : {}),
        } as unknown as HostFrame));
        return;
      }
      if (frame.type === "subscribe_fleet") {
        queueMicrotask(() => emit({ type: "fleet", subId: frame.subId, snapshot: FLEET }));
        return;
      }
      if (frame.type === "subscribe_settings") {
        const remote = "machine" in frame && frame.machine;
        queueMicrotask(() => emit({
          type: "settings", subId: frame.subId,
          settings: remote ? B_SETTINGS : { ...DEFAULT_HOST_SETTINGS, mcpServers: {} },
          externalMcpInjectionEnabled: true,
          ...(remote ? { machine: MAC_B } : {}),
        } as unknown as HostFrame));
        return;
      }
      if ("reqId" in frame && typeof frame.reqId === "string") {
        const reply = answer(frame as ClientFrame & { reqId: string });
        if (reply) queueMicrotask(() => emit(reply));
      }
    },
  };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
  return { client, transport, sent };
}

const ok = (reqId: string, value: Record<string, unknown> = {}) =>
  ({ type: "command_result", reqId, ok: true, value } as unknown as HostFrame);
const unknown = (reqId: string) =>
  ({ type: "command_result", reqId, ok: false, error: { code: "unknown_outcome", reason: "disconnected", message: "Mac B may have done it", retryable: true } } as unknown as HostFrame);

const mounted: Array<() => Promise<void>> = [];
afterEach(async () => { for (const end of mounted.splice(0)) await end(); });

async function mount(client: HostClient, transport: Transport, child: ReturnType<typeof createElement>) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(createElement(HostProvider, {
      value: { client, now: () => new Date("2026-12-08T00:00:00.000Z"), send: (f: ClientFrame) => transport.send(f), transport, rawTransport: transport } as unknown as React.ComponentProps<typeof HostProvider>["value"],
      children: createElement(V1I18n, null, createElement(SettingsScopeProvider, {
        pathname: SETTINGS_INTEGRATIONS_PATH, selectedMachineId: MAC_B.nodeId, onSelectMachine: () => {}, children: child,
      })),
    }));
    await flush();
  });
  await act(async () => { await flush(); });
  mounted.push(async () => { await act(async () => { root.unmount(); }); container.remove(); client.close(); });
  return container;
}

function probe() {
  const ref: { current: HostSkillsMcpState | null } = { current: null };
  function Probe() { ref.current = useHostSkillsMcpSettings(); return null; }
  return { ref, element: createElement(Probe) };
}

describe("Settings > Skills & MCP on another machine", () => {
  it("lists, removes and edits on Mac B with its machine and holds an unanswered removal's key", async () => {
    let removals = 0;
    const { client, transport, sent } = makeHost(true, (frame) => {
      if (frame.type === "rescan_global_skills") return ok(frame.reqId, { globalSkills: B_SKILLS });
      if (frame.type === "remove_global_skill") {
        removals += 1;
        // Two lost answers, then the target answers (its dedupe would replay the first removal).
        return removals <= 2 ? unknown(frame.reqId) : ok(frame.reqId, { globalSkills: { ...B_SKILLS, skills: [] } });
      }
      if (frame.type === "patch_mcp_server" || frame.type === "remove_mcp_server") return ok(frame.reqId);
      return null;
    });
    const { ref, element } = probe();
    await mount(client, transport, element);

    expect(ref.current?.remoteTarget).toEqual(MAC_B);
    const scan = sent.find((f) => f.type === "rescan_global_skills");
    expect(scan).toMatchObject({ machine: MAC_B });
    expect(scan && "threadId" in scan).toBe(false);
    expect(ref.current?.skillsInventory?.skills.map((s) => s.name)).toEqual(["goat:target-only"]);

    let first: Awaited<ReturnType<HostSkillsMcpState["removeGlobalSkill"]>> | undefined;
    await act(async () => { first = await ref.current!.removeGlobalSkill("goat:target-only"); await flush(); });
    expect(first?.ok).toBe(false);
    let second: typeof first;
    await act(async () => { second = await ref.current!.removeGlobalSkill("goat:target-only"); await flush(); });
    expect(second?.ok).toBe(true);
    const removes = sent.filter((f) => f.type === "remove_global_skill") as Array<{ clientRequestId: string; machine?: MachineRef }>;
    expect(removes).toHaveLength(3);
    expect(new Set(removes.map((f) => f.clientRequestId)).size).toBe(1);
    expect(removes.every((f) => f.machine?.nodeId === MAC_B.nodeId)).toBe(true);
    expect(ref.current?.skillsInventory?.skills).toEqual([]);

    // A toggle and a dropped key cross as a patch: no command, argument, URL or secret text.
    let edited: Awaited<ReturnType<HostSkillsMcpState["upsertMcpServer"]>> | undefined;
    await act(async () => {
      await ref.current!.upsertMcpServer("linear", { transport: "http", enabled: false, url: "https://mcp.linear.app/sse", headers: {} });
      // New text for another machine never leaves this window.
      edited = await ref.current!.upsertMcpServer("linear", { transport: "http", enabled: true, url: "https://mcp.linear.app/sse?token=x", headers: {} });
      await ref.current!.removeMcpServer("linear");
      await flush();
    });
    expect(edited?.ok).toBe(false);
    const patches = sent.filter((f) => f.type === "patch_mcp_server");
    expect(patches).toEqual([
      expect.objectContaining({ name: "linear", enabled: false, removeKeys: ["Authorization"], machine: MAC_B }),
    ]);
    expect(JSON.stringify(patches)).not.toContain("mcp.linear.app");
    expect(sent.filter((f) => f.type === "upsert_mcp_server")).toHaveLength(0);
    expect(sent.find((f) => f.type === "remove_mcp_server")).toMatchObject({ name: "linear", machine: MAC_B });
  });

  it("an older home host never gets them: the page stays read-only for Mac B and nothing is sent", async () => {
    const { client, transport, sent } = makeHost(false, () => null);
    const { ref, element } = probe();
    await mount(client, transport, element);
    expect(ref.current?.isRemoteScope).toBe(true);
    expect(ref.current?.remoteTarget).toBeNull();
    let res: Awaited<ReturnType<HostSkillsMcpState["removeMcpServer"]>> | undefined;
    await act(async () => { res = await ref.current!.removeMcpServer("linear"); });
    expect(res).toMatchObject({ ok: false });
    // Direct client calls for Mac B are refused before they leave, too.
    const direct = await client.removeGlobalSkill("goat:x", undefined, MAC_B);
    expect(direct.ok).toBe(false);
    expect(direct.error?.reason).toBe("remote_outdated");
    expect(sent.filter((f) => ["rescan_global_skills", "remove_global_skill", "remove_mcp_server", "patch_mcp_server", "upsert_mcp_server"].includes(f.type))).toHaveLength(0);
    // A thread's skills on Mac B (the composer's remoteSkills path) are not this gate's: still sent.
    void client.rescanGlobalSkills({ threadId: "thr-b" as never, machine: MAC_B });
    expect(sent.filter((f) => f.type === "rescan_global_skills")).toEqual([
      expect.objectContaining({ threadId: "thr-b", machine: MAC_B }),
    ]);
  });

  it("shows Mac B's servers and skills, and its MCP dialog keeps secrets without a value field", async () => {
    const { client, transport } = makeHost(true, (frame) =>
      frame.type === "rescan_global_skills" ? ok(frame.reqId, { globalSkills: B_SKILLS }) : null,
    );
    const container = await mount(client, transport, createElement(SkillsMcpSettingsScreen));
    expect(container.querySelector("[data-mcp-remote-only]")).toBeNull();
    expect(container.querySelector("[data-global-skills-remote-only]")).toBeNull();
    expect(container.textContent).toContain("linear");
    expect(container.textContent).toContain("goat:target-only");
    // Servers are added on their own machine (their command, arguments and URL can hold credentials).
    expect(Array.from(container.querySelectorAll("button")).map((b) => b.textContent?.trim())).not.toContain("Add server");

    const edit = Array.from(container.querySelectorAll("button")).find((b) => b.textContent?.trim() === "Edit");
    await act(async () => { edit!.click(); await flush(); });
    const note = document.body.querySelector("[data-mcp-secrets-stay-on]");
    expect(note?.textContent).toContain("secret values stay on Mac B");
    expect(document.body.querySelector<HTMLInputElement>("#mcp-url")?.disabled).toBe(true);
    expect(document.body.querySelector<HTMLInputElement>("#mcp-name")?.disabled).toBe(true);
    const buttons = Array.from(document.body.querySelectorAll("button")).map((b) => b.textContent?.trim());
    expect(buttons).not.toContain("Add key");
    const value = document.body.querySelector<HTMLInputElement>('input[type="password"]');
    expect(value?.disabled).toBe(true);
  });

  it("with remoteMcpEdit, adds and edits a whole server on Mac B from this window and keeps no secret here", async () => {
    const TYPED = "typed-at-home-secret-778899";
    const { client, transport, sent } = makeHost(true, (frame) => {
      if (frame.type === "rescan_global_skills") return ok(frame.reqId, { globalSkills: B_SKILLS });
      if (frame.type === "upsert_mcp_server") {
        const f = frame as unknown as { name: string; server: { transport: string; command?: string; args?: string[]; url?: string } };
        // Mac B answers with the saved server as another machine sees it: secrets only as set.
        const mcpServer = f.server.transport === "stdio"
          ? { transport: "stdio", enabled: true, command: f.server.command, args: f.server.args ?? [], env: { FILES_TOKEN: { hasValue: true, source: "stored" } } }
          : { transport: "http", enabled: true, url: f.server.url, headers: { Authorization: { hasValue: true, source: "stored" } } };
        return ok(frame.reqId, { mcpServer });
      }
      return null;
    }, true);
    const container = await mount(client, transport, createElement(SkillsMcpSettingsScreen));
    const button = (label: string) =>
      Array.from(document.body.querySelectorAll("button")).find((b) => b.textContent?.trim() === label);
    const type = async (el: HTMLInputElement | HTMLTextAreaElement | null, value: string) => {
      expect(el).not.toBeNull();
      expect(el!.disabled).toBe(false);
      const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
      await act(async () => {
        Object.getOwnPropertyDescriptor(proto, "value")!.set!.call(el, value);
        el!.dispatchEvent(new Event("input", { bubbles: true }));
        await flush();
      });
    };

    await act(async () => { button("Add server")!.click(); await flush(); });
    expect(document.body.querySelector("[data-mcp-saves-on]")?.textContent).toContain("Saved on Mac B");
    expect(document.body.querySelector("[data-mcp-secrets-stay-on]")).toBeNull();
    await type(document.body.querySelector<HTMLInputElement>("#mcp-name"), "files");
    await type(document.body.querySelector<HTMLInputElement>("#mcp-command"), "/usr/local/bin/files-mcp");
    await type(document.body.querySelector<HTMLTextAreaElement>("#mcp-args"), "--root" + String.fromCharCode(10) + "/srv");
    await act(async () => { button("Add key")!.click(); await flush(); });
    await type(document.body.querySelector<HTMLInputElement>('input[aria-label="Key 1"]'), "FILES_TOKEN");
    await type(document.body.querySelector<HTMLInputElement>('input[type="password"]'), TYPED);
    await act(async () => { button("Save")!.click(); await flush(); });
    await act(async () => { await flush(); });

    const upserts = sent.filter((f) => f.type === "upsert_mcp_server") as Array<Record<string, unknown>>;
    expect(upserts).toHaveLength(1);
    expect(upserts[0]).toMatchObject({
      name: "files",
      machine: MAC_B,
      server: { transport: "stdio", command: "/usr/local/bin/files-mcp", args: ["--root", "/srv"], env: { FILES_TOKEN: { kind: "value", value: TYPED } } },
    });
    // The dialog closed; the page shows the saved server with its key as set, and the typed value is nowhere here.
    expect(document.body.querySelector("[data-mcp-saves-on]")).toBeNull();
    expect(container.textContent).toContain("files");
    expect(container.innerHTML).not.toContain(TYPED);
    expect(document.body.innerHTML).not.toContain(TYPED);
    expect(JSON.stringify(window.localStorage)).not.toContain(TYPED);

    // Editing Mac B's linear server: URL and value fields are open, a stored secret is kept as is.
    const editButton = Array.from(container.querySelector('[aria-label="Enable linear"]')!.parentElement!.querySelectorAll("button"))
      .find((b) => b.textContent?.trim() === "Edit");
    expect(editButton).toBeTruthy();
    await act(async () => { editButton!.click(); await flush(); });
    expect(document.body.textContent).toContain("Edit linear");
    await type(document.body.querySelector<HTMLInputElement>("#mcp-url"), "https://mcp.linear.app/v2/sse");
    // The stored header stays as it is unless a new value is typed (its name is fixed while it is kept).
    expect(document.body.querySelector<HTMLInputElement>('input[aria-label="Key 1"]')?.disabled).toBe(true);
    await act(async () => { button("Save")!.click(); await flush(); });
    await act(async () => { await flush(); });
    const second = sent.filter((f) => f.type === "upsert_mcp_server").at(-1) as Record<string, unknown>;
    expect(second).toMatchObject({
      name: "linear",
      machine: MAC_B,
      server: { transport: "http", url: "https://mcp.linear.app/v2/sse", headers: { Authorization: { kind: "keep" } } },
    });
  });
});
