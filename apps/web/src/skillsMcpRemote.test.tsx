// @vitest-environment jsdom
// Settings > Skills & MCP on another machine of the fleet (R2 remote parity S2): with host_status.remoteSkillsMcp the
// page lists, rescans and removes that machine's global skills and edits its MCP servers there; secret values are
// never typed for it; an older home host keeps the page read-only for that machine.
import { act, createElement, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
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
// The client tells its listeners about a connection change in the next animation frame; this one is queued behind it.
const nextFrame = async () => { await new Promise<void>((resolve) => requestAnimationFrame(() => resolve())); await flush(); };

type Answer = (frame: ClientFrame & { reqId: string }) => HostFrame | null;

/** A home host that forwards Skills & MCP (or not) to Mac B and answers each command with `answer`. */
function makeHost(remoteSkillsMcp: boolean, answer: Answer, remoteMcpEdit = false, localServers: Record<string, unknown> = {}) {
  const frameCbs = new Set<(frame: HostFrame) => void>();
  const stateCbs = new Set<(state: ConnectionState) => void>();
  const sent: ClientFrame[] = [];
  const emit = (frame: HostFrame) => { for (const cb of [...frameCbs]) cb(frame); };
  let localSubId = "";
  let state: ConnectionState = "open";
  const transport: Transport = {
    get state() { return state; },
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
      if (frame.type === "subscribe_fleet_summary") {
        queueMicrotask(() => emit({ type: "error", subId: frame.subId, code: "unknown_frame", message: "unknown variant `subscribe_fleet_summary`" } as unknown as HostFrame));
        return;
      }
      if (frame.type === "subscribe_fleet") {
        queueMicrotask(() => emit({ type: "fleet", subId: frame.subId, snapshot: FLEET }));
        return;
      }
      if (frame.type === "subscribe_settings") {
        const remote = "machine" in frame && frame.machine;
        if (!remote) localSubId = frame.subId;
        queueMicrotask(() => emit({
          type: "settings", subId: frame.subId,
          settings: remote ? B_SETTINGS : { ...DEFAULT_HOST_SETTINGS, mcpServers: localServers },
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
  /** This machine's servers changed outside this window (another client, or a hand edit of settings.json). */
  const pushLocalServers = (servers: Record<string, unknown>) => emit({
    type: "settings", subId: localSubId, settings: { ...DEFAULT_HOST_SETTINGS, mcpServers: servers }, externalMcpInjectionEnabled: true,
  } as unknown as HostFrame);
  const setConnection = (next: ConnectionState) => { state = next; for (const cb of [...stateCbs]) cb(next); };
  return { client, transport, sent, pushLocalServers, setConnection };
}

const ok = (reqId: string, value: Record<string, unknown> = {}) =>
  ({ type: "command_result", reqId, ok: true, value } as unknown as HostFrame);
const unknown = (reqId: string) =>
  ({ type: "command_result", reqId, ok: false, error: { code: "unknown_outcome", reason: "disconnected", message: "Mac B may have done it", retryable: true } } as unknown as HostFrame);

const mounted: Array<() => Promise<void>> = [];
afterEach(async () => { for (const end of mounted.splice(0)) await end(); });

const scope: { select: (nodeId: string) => void } = { select: () => {} };
function Scoped({ initial, child }: { readonly initial: string | null; readonly child: ReturnType<typeof createElement> }) {
  const [selected, setSelected] = useState<string | null>(initial);
  scope.select = setSelected;
  return createElement(SettingsScopeProvider, { pathname: SETTINGS_INTEGRATIONS_PATH, selectedMachineId: selected, onSelectMachine: setSelected, children: child });
}

async function mount(client: HostClient, transport: Transport, child: ReturnType<typeof createElement>, initial: string | null = MAC_B.nodeId) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(createElement(HostProvider, {
      value: { client, now: () => new Date("2026-12-08T00:00:00.000Z"), send: (f: ClientFrame) => transport.send(f), transport, rawTransport: transport } as unknown as React.ComponentProps<typeof HostProvider>["value"],
      children: createElement(V1I18n, null, createElement(Scoped, { initial, child })),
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

const FILES = { transport: "stdio", enabled: true, command: "files-mcp", args: [], env: { FILES_TOKEN: { hasValue: true, source: "stored" } } };
const LOCAL_SKILLS = { globalSkillsDir: "/Users/a/.goat2/skills", skills: [{ ...B_SKILLS.skills[0], name: "goat:local-only" }] };
const answerSkills: Answer = (frame) => (frame.type === "rescan_global_skills"
  ? ok(frame.reqId, { globalSkills: "machine" in frame && frame.machine ? B_SKILLS : LOCAL_SKILLS })
  : null);

function find<T extends HTMLElement>(selector: string): T {
  const el = document.body.querySelector<T>(selector);
  if (!el) throw new Error("nothing matches " + selector);
  return el;
}
const buttons = (label: string) => [...document.body.querySelectorAll("button")].filter((b) => b.textContent?.trim() === label);
const press = async (el: HTMLElement | undefined) => {
  if (!el) throw new Error("no such button");
  await act(async () => { el.click(); await flush(); });
};
const typeInto = async (selector: string, value: string) => {
  const el = find<HTMLInputElement>(selector);
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
    await flush();
  });
};
const radio = (index: number) => [...document.body.querySelectorAll<HTMLInputElement>('input[name="mcp-transport"]')][index];
const upserts = (sent: ClientFrame[]) => sent.filter((f) => f.type === "upsert_mcp_server") as unknown as Array<Record<string, unknown>>;

describe("MCP server dialog while it is open", () => {
  const openFiles = async (selected: string | null = MAC_A.nodeId) => {
    const host = makeHost(true, answerSkills, true, { files: FILES });
    await mount(host.client, host.transport, createElement(SkillsMcpSettingsScreen), selected);
    await press(buttons("Edit")[0]);
    expect(document.body.textContent).toContain("Edit files");
    return host;
  };

  it("keeps each transport's keys apart: switching back restores them and a stored variable never becomes a header", async () => {
    const { sent } = await openFiles();
    await press(radio(1));
    expect(document.body.querySelector('input[aria-label="Key 1"]')).toBeNull();
    await typeInto("#mcp-url", "https://mcp.example.com/sse");
    await press(buttons("Add key")[0]);
    await typeInto('input[aria-label="Key 1"]', "Authorization");
    await typeInto('input[type="password"]', "Bearer typed");

    await press(radio(0));
    expect(find<HTMLInputElement>("#mcp-command").value).toBe("files-mcp");
    expect(find<HTMLInputElement>('input[aria-label="Key 1"]').value).toBe("FILES_TOKEN");
    expect(document.body.querySelectorAll('input[type="password"]')).toHaveLength(1);

    await press(radio(1));
    expect(find<HTMLInputElement>('input[aria-label="Key 1"]').value).toBe("Authorization");
    expect(find<HTMLInputElement>('input[type="password"]').value).toBe("Bearer typed");
    await press(buttons("Save")[0]);
    expect(upserts(sent)).toHaveLength(1);
    expect(upserts(sent)[0]?.server).toEqual({
      transport: "http", enabled: true, url: "https://mcp.example.com/sse", headers: { Authorization: { kind: "value", value: "Bearer typed" } },
    });
  });

  it("says a server was removed meanwhile, sends no save that would create it again, and offers Close", async () => {
    const { sent, pushLocalServers } = await openFiles();
    await typeInto("#mcp-command", "files-mcp-2");
    await act(async () => { pushLocalServers({}); await flush(); });
    expect(find('[data-mcp-dialog-blocked="removed"]').getAttribute("role")).toBe("alert");
    expect(find('[data-mcp-dialog-blocked="removed"]').textContent).toContain("This server was removed while you were editing it");
    expect((buttons("Save")[0] as HTMLButtonElement).disabled).toBe(true);
    expect(find<HTMLInputElement>("#mcp-command").value).toBe("files-mcp-2");
    // Enter in a field submits the form without the button.
    await act(async () => { find("#mcp-server-form").dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); await flush(); });
    expect(upserts(sent)).toHaveLength(0);
    await press(buttons("Close").find((b) => !b.hasAttribute("aria-label")));
    expect(document.body.querySelector("#mcp-server-form")).toBeNull();
  });

  it.each([
    ["this machine", MAC_A.nodeId],
    ["All environments", null],
  ])("keeps what was typed through a dropped connection and saves it after the host is back (%s)", async (_scope, selected) => {
    const { sent, setConnection } = await openFiles(selected);
    await typeInto("#mcp-command", "files-mcp-2");
    await act(async () => { setConnection("closed"); await nextFrame(); });
    expect(find('[data-mcp-dialog-blocked="not-ready"]').textContent).not.toContain("removed");
    expect((buttons("Save")[0] as HTMLButtonElement).disabled).toBe(true);
    await act(async () => { setConnection("open"); await nextFrame(); });
    expect(document.body.querySelector("[data-mcp-dialog-blocked]")).toBeNull();
    expect(find<HTMLInputElement>("#mcp-command").value).toBe("files-mcp-2");
    await press(buttons("Save")[0]);
    expect(upserts(sent)[0]).toMatchObject({ name: "files", server: { command: "files-mcp-2", env: { FILES_TOKEN: { kind: "keep" } } } });
  });

  it("keeps saying where Mac B's values are stored, and its fields closed, while the connection is down", async () => {
    for (const [remoteMcpEdit, note, urlDisabled] of [[false, "[data-mcp-secrets-stay-on]", true], [true, "[data-mcp-saves-on]", false]] as const) {
      const host = makeHost(true, answerSkills, remoteMcpEdit);
      await mount(host.client, host.transport, createElement(SkillsMcpSettingsScreen));
      await press(buttons("Edit")[0]);
      await act(async () => { host.setConnection("closed"); await nextFrame(); });
      expect(document.body.querySelector("[data-mcp-dialog-blocked]"), note).not.toBeNull();
      expect(find(note).textContent).toContain("Mac B");
      expect(find<HTMLInputElement>("#mcp-url").disabled).toBe(urlDisabled);
      for (const end of mounted.splice(0)) await end();
    }
  });

  it("closes the edit and removal dialogs when another machine is chosen, even one with the same server and skill", async () => {
    const both: Answer = (frame) => (frame.type === "rescan_global_skills" ? ok(frame.reqId, { globalSkills: B_SKILLS }) : null);
    const { client, transport, sent } = makeHost(true, both, true, { linear: FILES, "only-on-a": FILES });
    await mount(client, transport, createElement(SkillsMcpSettingsScreen), MAC_A.nodeId);
    const toMacBAndBack = async (dialogText: string) => {
      expect(document.body.textContent).toContain(dialogText);
      await act(async () => { scope.select(MAC_B.nodeId); await flush(); });
      expect(document.body.textContent).toContain("linear_goat");
      expect(document.body.textContent).toContain("goat:target-only");
      expect(document.body.textContent).not.toContain("only-on-a");
      expect(document.body.textContent).not.toContain(dialogText);
      await act(async () => { scope.select(MAC_A.nodeId); await flush(); });
      expect(document.body.textContent).toContain("only-on-a");
      expect(document.body.textContent).not.toContain(dialogText);
    };
    await press(buttons("Edit")[0]);
    await toMacBAndBack("Edit linear");
    await press(buttons("Remove")[0]);
    await toMacBAndBack("Remove linear?");
    await press(buttons("Remove").at(-1));
    await toMacBAndBack("Remove goat:target-only?");
    expect(sent.filter((f) => ["remove_mcp_server", "remove_global_skill"].includes(f.type))).toHaveLength(0);
  });

  it("drops a removal question whose server or skill went away meanwhile, also when it comes back", async () => {
    let skills = LOCAL_SKILLS.skills;
    const answer: Answer = (frame) => (frame.type === "rescan_global_skills" ? ok(frame.reqId, { globalSkills: { ...LOCAL_SKILLS, skills } }) : null);
    const { client, transport, pushLocalServers } = makeHost(true, answer, true, { files: FILES });
    await mount(client, transport, createElement(SkillsMcpSettingsScreen), MAC_A.nodeId);
    await press(buttons("Remove")[0]);
    expect(document.body.textContent).toContain("Remove files?");
    for (const servers of [{}, { files: FILES }]) {
      await act(async () => { pushLocalServers(servers); await flush(); });
      expect(document.body.textContent).not.toContain("Remove files?");
    }
    await press(buttons("Remove").at(-1));
    expect(document.body.textContent).toContain("Remove goat:local-only?");
    for (const next of [[], LOCAL_SKILLS.skills]) {
      skills = next;
      await press(buttons("Rescan")[0]);
      expect(document.body.textContent).not.toContain("Remove goat:local-only?");
    }
    expect(document.body.textContent).toContain("goat:local-only");
  });
});

describe("Copying the skills folder path", () => {
  afterEach(() => {
    vi.useRealTimers();
    Reflect.deleteProperty(navigator, "clipboard");
  });

  it("says when the path was not copied, with no clipboard or a refused one, and shows Copied for two seconds", async () => {
    const { client, transport } = makeHost(true, answerSkills);
    await mount(client, transport, createElement(SkillsMcpSettingsScreen), MAC_A.nodeId);
    const failed = () => document.body.querySelector("[data-skills-folder-copy-failed]");
    await press(buttons("Copy path")[0]);
    expect(failed()?.getAttribute("role")).toBe("alert");
    expect(failed()?.textContent).toBe("Couldn't copy to the clipboard.");

    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    writeText.mockRejectedValueOnce(new Error("denied"));
    await press(buttons("Copy path")[0]);
    expect(failed()).not.toBeNull();

    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    await press(buttons("Copy path")[0]);
    expect(writeText).toHaveBeenLastCalledWith("/Users/a/.goat2/skills");
    expect(failed()).toBeNull();
    expect(buttons("Copied")).toHaveLength(1);
    await act(async () => { vi.advanceTimersByTime(1_900); });
    expect(buttons("Copied")).toHaveLength(1);
    await act(async () => { vi.advanceTimersByTime(200); });
    expect(buttons("Copied")).toHaveLength(0);
  });
});
