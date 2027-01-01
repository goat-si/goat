// @vitest-environment jsdom
// PRD part7/index done-condition 2 and part7/lifecycle "profile fence" (UI half): Settings > Bots > Tools edits
// BotProfile.tools through update_bot, lifted from GOAT 1 GoatBotToolsField.tsx @ 916b5ccc1b2 (an "Allow all" switch per
// kind, one name per line otherwise). Narrowing says first that it stops the bot's running work; a host without
// host_status.botTools gets no tools field at all (an older host would drop it and answer ok). Red-first.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { BotProfile, BotTools, ServerProviderEntry } from "@goat2/contracts-rs";
import { HostProvider } from "../../host/HostProvider.tsx";
import { HostClient } from "../../host/client.ts";
import { demoProviderEntries } from "../../host/fakeProviders.ts";
import { memoryStorage } from "../../host/outbox.ts";
import type { ClientFrame, HostFrame } from "../../host/wire.ts";
import { BotSettingsMain } from "../../providers/BotSettings.tsx";
import { ProvidersProvider } from "../../providers/context.tsx";
import type { HostProviderPort } from "../../providers/hostProviderPort.ts";
import { BotChatTestTransport, installTimelineDomShims } from "../../bot-home/botChatTestHarness.tsx";
import { hasUnsavedSettingsDraft } from "../settingsUnsavedDraft.ts";
import { narrows } from "./ToolsCard.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const SCOUT: BotProfile = { botId: "scout", name: "Scout", purpose: "Finds things", face: { shape: "round", color: "slate", goat: false }, role: "member", sessionThreadId: "t-scout", defaultModelSelection: { instanceId: "codex", model: "gpt-6.1-sol" } };

const port = (entries: ReadonlyArray<ServerProviderEntry>): HostProviderPort => ({
  subscribe: (listener: (list: ReadonlyArray<ServerProviderEntry>) => void) => { listener(entries); return () => {}; },
  onRefused: () => () => {},
  watchState: () => () => {},
  call: vi.fn().mockResolvedValue(undefined),
}) as unknown as HostProviderPort;

let cleanup: (() => void) | null = null;
let restore: (() => void) | null = null;
beforeEach(() => { restore = installTimelineDomShims(); HTMLElement.prototype.scrollIntoView = vi.fn(); });
afterEach(() => { cleanup?.(); cleanup = null; restore?.(); restore = null; });

async function flush() {
  await act(async () => { for (let i = 0; i < 4; i++) await new Promise((r) => setTimeout(r, 0)); });
}

async function mount(status: Record<string, unknown>, bot: BotProfile = SCOUT) {
  const transport = new BotChatTestTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const cards = transport.sent.find((f) => f.type === "subscribe_cards") as Extract<ClientFrame, { type: "subscribe_cards" }>;
  transport.emit({ type: "bot_changed", subId: cards.subId, bot } as HostFrame);
  transport.emit({ type: "cards_caught_up", subId: cards.subId, cursor: { epoch: "e1", cardSeq: 1 } } as HostFrame);
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  const show = (open: boolean) => act(() => root.render(!open ? null :
    <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
      <ProvidersProvider port={port(demoProviderEntries("2026-12-01T10:00:00.000Z"))}>
        <BotSettingsMain botId="scout" onSelectBot={vi.fn()} onOpenSettings={vi.fn()} onBotDeleted={vi.fn()} />
      </ProvidersProvider>
    </HostProvider>,
  ));
  show(true);
  act(() => {
    for (const sub of transport.sent.filter((f) => f.type === "subscribe_host_status")) {
      if (sub.type === "subscribe_host_status") transport.emit({ type: "host_status", subId: sub.subId, pressure: { level: "normal" }, disk: { totalBytes: 1, freeBytes: 1 }, admission: { running: 0, starting: 0 }, ...status } as unknown as HostFrame);
    }
  });
  await flush();
  cleanup = () => { act(() => root.unmount()); host.remove(); client.close(); };
  const botChanged = (next: BotProfile) => act(() => transport.emit({ type: "bot_changed", subId: cards.subId, bot: next } as HostFrame));
  return { transport, host, botChanged, show };
}

const card = (host: HTMLElement) => host.querySelector<HTMLElement>('[data-bot-card="tools"]');
const button = (scope: HTMLElement | null, label: string) =>
  [...(scope?.querySelectorAll<HTMLButtonElement>("button") ?? [])].find((b) => b.textContent === label || b.getAttribute("aria-label") === label);
const toggle = (scope: HTMLElement | null, label: string) => scope?.querySelector<HTMLButtonElement>(`[role="switch"][aria-label="${label}"]`) ?? null;
const updates = (transport: BotChatTestTransport) => transport.sent.filter((f) => f.type === "update_bot");

function type(el: HTMLTextAreaElement, value: string) {
  act(() => {
    Object.getOwnPropertyDescriptor(window.HTMLTextAreaElement.prototype, "value")?.set?.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

describe("Settings > Bots > Tools", () => {
  it("without host_status.botTools: says the host can't limit tools, shows no switches and sends nothing", async () => {
    const { transport, host } = await mount({});
    const tools = card(host);
    expect(tools).not.toBeNull();
    expect(tools!.textContent).toContain("This host can't limit a bot's tools. Update GOAT on it to choose Scout's tools.");
    expect(tools!.querySelector('[role="switch"]')).toBeNull();
    expect(updates(transport).some((f) => "tools" in f)).toBe(false);
  });

  it("narrows skills to named ones: warns that saving stops Scout's work, then sends exactly those tools", async () => {
    const { transport, host } = await mount({ botTools: true });
    const tools = card(host)!;
    const mcp = toggle(tools, "Allow all MCP servers")!;
    const skills = toggle(tools, "Allow all skills")!;
    expect(mcp.getAttribute("aria-checked")).toBe("true");
    expect(skills.getAttribute("aria-checked")).toBe("true");
    expect(tools.querySelector('textarea[aria-label="Allowed skills"]')).toBeNull();
    expect(tools.textContent).not.toContain("Saving stops");

    act(() => skills.click());
    const list = tools.querySelector<HTMLTextAreaElement>('textarea[aria-label="Allowed skills"]')!;
    expect(list).not.toBeNull();
    type(list, "github\n  linear \n\ngithub\n");
    expect(tools.textContent).toContain("Saving stops Scout's running work. Providers that can't keep to the new limits refuse Scout's new work.");

    await act(async () => { button(tools, "Save")!.click(); });
    await flush();
    const sent = updates(transport).at(-1) as Extract<ClientFrame, { type: "update_bot" }>;
    expect(sent.botId).toBe("scout");
    expect(sent.tools).toEqual({ mcpServers: "all", skills: ["github", "linear"] });
    expect(Object.keys(sent).filter((k) => !["type", "reqId", "clientRequestId", "botId", "tools"].includes(k))).toEqual([]);
  });

  it("a bot with limited tools says where it runs; allowing all again sends all/all without the stop warning", async () => {
    const { transport, host } = await mount({ botTools: true }, { ...SCOUT, tools: { mcpServers: ["github"], skills: "all" } });
    const tools = card(host)!;
    expect(tools.textContent).toContain("Scout runs only on providers that can keep to its tool limits.");
    expect(tools.querySelector<HTMLTextAreaElement>('textarea[aria-label="Allowed MCP servers"]')!.value).toBe("github");
    expect(button(tools, "Save")!.disabled).toBe(true);

    act(() => toggle(tools, "Allow all MCP servers")!.click());
    expect(tools.textContent).not.toContain("Saving stops");
    await act(async () => { button(tools, "Save")!.click(); });
    await flush();
    const sent = updates(transport).at(-1) as Extract<ClientFrame, { type: "update_bot" }>;
    expect(sent.tools).toEqual({ mcpServers: "all", skills: "all" });
  });

  it("keeps another client's change to the kind the person did not edit (review P2)", async () => {
    const { transport, host, botChanged } = await mount({ botTools: true });
    const tools = card(host)!;
    act(() => toggle(tools, "Allow all skills")!.click());
    type(tools.querySelector<HTMLTextAreaElement>('textarea[aria-label="Allowed skills"]')!, "github");
    botChanged({ ...SCOUT, tools: { mcpServers: ["linear"], skills: "all" } });
    expect(toggle(tools, "Allow all MCP servers")!.getAttribute("aria-checked")).toBe("false");
    expect(tools.querySelector<HTMLTextAreaElement>('textarea[aria-label="Allowed MCP servers"]')!.value).toBe("linear");
    expect(tools.querySelector<HTMLTextAreaElement>('textarea[aria-label="Allowed skills"]')!.value).toBe("github");
    await act(async () => { button(tools, "Save")!.click(); });
    await flush();
    const sent = updates(transport).at(-1) as Extract<ClientFrame, { type: "update_bot" }>;
    expect(sent.tools).toEqual({ mcpServers: ["linear"], skills: ["github"] });
  });

  it("keeps a list in work when the page is left, and names a newer one before replacing it", async () => {
    const { host, botChanged, show } = await mount({ botTools: true });
    act(() => toggle(card(host), "Allow all skills")!.click());
    const list = () => card(host)!.querySelector<HTMLTextAreaElement>('textarea[aria-label="Allowed skills"]')!;
    type(list(), "github");
    show(false);
    expect(card(host)).toBeNull();
    show(true);
    await flush();
    expect(list().value).toBe("github");
    expect(button(card(host), "Save")).toBeDefined();
    botChanged({ ...SCOUT, tools: { mcpServers: "all", skills: ["notes"] } });
    expect(list().value).toBe("github");
    expect(card(host)!.textContent).toContain("This changed while you were writing.");
    expect(button(card(host), "Replace with mine")).toBeDefined();
    act(() => button(card(host), "Use the new version")!.click());
    expect(list().value).toBe("notes");
  });

  it("an edit changed back follows a newer host value instead of holding it off (review P2)", async () => {
    const { host, botChanged } = await mount({ botTools: true });
    const tools = card(host)!;
    act(() => toggle(tools, "Allow all skills")!.click());
    act(() => toggle(tools, "Allow all skills")!.click());
    botChanged({ ...SCOUT, tools: { mcpServers: "all", skills: ["notes"] } });
    expect(toggle(tools, "Allow all skills")!.getAttribute("aria-checked")).toBe("false");
    expect(tools.querySelector<HTMLTextAreaElement>('textarea[aria-label="Allowed skills"]')!.value).toBe("notes");
    expect(button(tools, "Save")!.disabled).toBe(true);
    expect(button(tools, "Discard")!.disabled).toBe(true);
  });

  it("locks the switches and lists while a save runs, so nothing typed then is lost (review P2)", async () => {
    const { host } = await mount({ botTools: true });
    const tools = card(host)!;
    act(() => toggle(tools, "Allow all skills")!.click());
    type(tools.querySelector<HTMLTextAreaElement>('textarea[aria-label="Allowed skills"]')!, "github");
    await act(async () => { button(tools, "Save")!.click(); });
    expect(tools.querySelector<HTMLTextAreaElement>('textarea[aria-label="Allowed skills"]')!.readOnly).toBe(true);
    expect(toggle(tools, "Allow all skills")!.disabled).toBe(true);
    expect(toggle(tools, "Allow all MCP servers")!.disabled).toBe(true);
  });
  it("B-14: keeps out named skills when the host takes except lists, and never offers it to a host that does not", async () => {
    const older = await mount({ botTools: true });
    act(() => toggle(card(older.host)!, "Allow all skills")!.click());
    expect(card(older.host)!.querySelector('[data-tools-skill-mode]')).toBeNull();
    cleanup?.(); cleanup = null;

    const { transport, host } = await mount({ botTools: true, botSkillsDenylist: true });
    const tools = card(host)!;
    act(() => toggle(tools, "Allow all skills")!.click());
    const modes = tools.querySelector<HTMLElement>('[role="radiogroup"][aria-label="Which skills"]')!;
    expect(modes).not.toBeNull();
    const radio = (label: string) => [...modes.querySelectorAll<HTMLButtonElement>('[role="radio"]')].find((b) => b.textContent === label)!;
    expect(radio("Only these").getAttribute("aria-checked")).toBe("true");
    act(() => radio("All but these").click());
    expect(radio("All but these").getAttribute("aria-checked")).toBe("true");
    type(tools.querySelector<HTMLTextAreaElement>('textarea[aria-label="Skills to leave out"]')!, "deploy\n deploy \nbilling");
    expect(tools.textContent).toContain("Saving stops Scout's running work.");
    await act(async () => { button(tools, "Save")!.click(); });
    await flush();
    const sent = updates(transport).at(-1) as Extract<ClientFrame, { type: "update_bot" }>;
    expect(sent.tools).toEqual({ mcpServers: "all", skills: { except: ["deploy", "billing"] } });
  });

  it("B-14: a saved except list shows as one, and letting a skill back in does not warn of a stop", async () => {
    const { host } = await mount({ botTools: true, botSkillsDenylist: true }, { ...SCOUT, tools: { mcpServers: "all", skills: { except: ["deploy", "billing"] } } });
    const tools = card(host)!;
    expect(toggle(tools, "Allow all skills")!.getAttribute("aria-checked")).toBe("false");
    const list = tools.querySelector<HTMLTextAreaElement>('textarea[aria-label="Skills to leave out"]')!;
    expect(list.value).toBe("deploy\nbilling");
    type(list, "deploy");
    expect(tools.textContent).not.toContain("Saving stops");
    expect(button(tools, "Save")!.disabled).toBe(false);
  });

  it("refuses a name longer than 256 characters before sending", async () => {
    const { transport, host } = await mount({ botTools: true });
    const tools = card(host)!;
    act(() => toggle(tools, "Allow all MCP servers")!.click());
    type(tools.querySelector<HTMLTextAreaElement>('textarea[aria-label="Allowed MCP servers"]')!, "x".repeat(257));
    expect(tools.querySelector('[role="alert"]')?.textContent).toBe("Each name can be at most 256 characters.");
    expect(button(tools, "Save")!.disabled).toBe(true);
    expect(updates(transport)).toHaveLength(0);
  });

  it("defaults unscoped bot connector access to read_write and preserves explicit empty allowedAccounts []", async () => {
    const fetchSpy = vi.spyOn(globalThis, "fetch").mockResolvedValue(
      new Response(
        JSON.stringify({
          machineId: "local",
          isLocal: true,
          botConnectorScopesSupported: true,
          connectors: [
            {
              id: "gmail",
              displayName: "Gmail",
              tier: "tier1_mcp",
              origin: "catalog",
              placement: { kind: "remote_url" },
              enabled: true,
              onboardingState: "connected",
              accounts: [
                { id: "work", label: "Work", authKind: "oauth", isDefault: true, needsSignIn: false },
                { id: "personal", label: "Personal", authKind: "oauth", isDefault: false, needsSignIn: false },
              ],
              surfaceHash: "sha256:a",
              health: "healthy",
              spec: {
                tierKind: "mcp",
                transport: "streamable_http",
                url: "https://gmailmcp.googleapis.com/mcp/v1",
                args: [],
                oauth_supported: true,
                byo_client_id_supported: true,
                requires_macos_automation: false,
                requires_draft_to_send_approval: true,
              },
            },
          ],
          catalog: [],
          channels: [],
          standingGrants: [],
          pendingApprovals: [],
        }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      ),
    );
    try {
      const { transport, host } = await mount({ botTools: true });
      await flush();
      const tools = card(host)!;
      const rwBtn = tools.querySelector<HTMLButtonElement>('[data-bot-connector-access="gmail:read_write"]');
      const offBtn = tools.querySelector<HTMLButtonElement>('[data-bot-connector-access="gmail:off"]');
      expect(rwBtn).not.toBeNull();
      expect(rwBtn!.getAttribute("aria-checked")).toBe("true");
      expect(rwBtn!.tabIndex).toBe(0);
      expect(offBtn!.tabIndex).toBe(-1);
      expect(tools.getAttribute("data-settings-unsaved-draft")).toBeNull();
      expect(hasUnsavedSettingsDraft()).toBe(false);

      // ArrowLeft moves selection to read_only and updates roving tabIndex, then ArrowRight returns to read_write.
      act(() => {
        rwBtn!.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowLeft", bubbles: true, cancelable: true }));
      });
      const roBtn = tools.querySelector<HTMLButtonElement>('[data-bot-connector-access="gmail:read_only"]')!;
      expect(roBtn.getAttribute("aria-checked")).toBe("true");
      expect(roBtn.tabIndex).toBe(0);
      expect(tools.getAttribute("data-settings-unsaved-draft")).toBe("true");
      expect(hasUnsavedSettingsDraft()).toBe(true);
      act(() => {
        roBtn.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true }));
      });
      expect(rwBtn!.getAttribute("aria-checked")).toBe("true");

      // Discarding clears the connector draft and removes the unsaved Escape-guard marker.
      act(() => button(tools, "Discard")!.click());
      expect(tools.getAttribute("data-settings-unsaved-draft")).toBeNull();
      expect(hasUnsavedSettingsDraft()).toBe(false);

      // Clicking "personal" while "All accounts" is active narrows to ["work"] (excludes personal).
      const personalBtn = tools.querySelector<HTMLButtonElement>('[data-bot-connector-account="gmail:personal"]')!;
      act(() => personalBtn.click());
      expect(tools.getAttribute("data-settings-unsaved-draft")).toBe("true");
      expect(hasUnsavedSettingsDraft()).toBe(true);
      // Clicking "work" removes the last account -> explicit empty [] (NOT reverting to undefined/all!).
      const workBtn = tools.querySelector<HTMLButtonElement>('[data-bot-connector-account="gmail:work"]')!;
      act(() => workBtn.click());
      expect(tools.querySelector('[data-bot-connector-no-accounts="gmail"]')).not.toBeNull();

      await act(async () => { button(tools, "Save")!.click(); });
      await flush();
      const sent = updates(transport).at(-1) as Extract<ClientFrame, { type: "update_bot" }>;
      expect(sent.connectors?.connectors?.gmail?.allowedAccounts).toEqual([]);
    } finally {
      fetchSpy.mockRestore();
    }
  });
});


// B-14 review round 4: the card's narrowing check matches the host's (BotTools::narrowed), which treats both spellings
// of a GOAT skill as one skill; MCP server names stay exact.
describe("narrows: GOAT skill spellings", () => {
  const skills = (s: BotTools["skills"]): BotTools => ({ mcpServers: "all", skills: s });
  it("counts a change that keeps a GOAT skill out under its other spelling", () => {
    for (const [a, b] of [["goat:report", "report"], ["report", "goat:report"]] as const) {
      expect(narrows(skills([a]), skills({ except: [b] }))).toBe(true);
      expect(narrows(skills([a]), skills([a]))).toBe(false);
      expect(narrows(skills({ except: [a] }), skills({ except: [a] }))).toBe(false);
    }
    // `except report` keeps out the GOAT skill and a workspace `report`; `except goat:report` only the GOAT one.
    expect(narrows(skills({ except: ["goat:report"] }), skills({ except: ["report"] }))).toBe(true);
    expect(narrows(skills({ except: ["report"] }), skills({ except: ["goat:report"] }))).toBe(false);
    expect(narrows(skills(["goat:report"]), skills(["report"]))).toBe(false);
    expect(narrows(skills(["x"]), skills({ except: ["goat:report"] }))).toBe(false);
    expect(narrows({ mcpServers: ["goat:a"], skills: "all" }, { mcpServers: ["goat:a", "a"], skills: "all" })).toBe(false);
  });
});
