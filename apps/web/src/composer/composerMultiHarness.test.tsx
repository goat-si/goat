// @vitest-environment jsdom
// The "$", "@" and "/" menus with skills of every harness: which rows they list, what each row says, and which harness a
// thread counts as its own.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ComposerSkillEntry } from "@goat2/client";
import type { ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import { __resetComposerTriggerCachesForTests, buildSkillTriggerItems, buildSlashMenuItems, useComposerTriggerSources, type ComposerTriggerItem } from "./useComposerTriggerSources.ts";
import { ComposerTriggerMenu } from "./ComposerTriggerMenu.tsx";
import { buildUnifiedAtMentionItems } from "./composerUnifiedMentions.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const skill = (harnessId: string, name: string, extra: Partial<ComposerSkillEntry> = {}): ComposerSkillEntry =>
  ({ name, source: "agents", harnessId, path: "/home/user/." + harnessId + "/skills/" + name, ...extra });
const BASE = { globalSkills: [], disabledGlobalSkills: [], disabledBuiltInSkills: [] } as const;
const SLASH = { ...BASE, sideChatAvailable: false, canFork: false, showSkillsInSlashMenu: true } as const;
const REVIEWS = [skill("grok", "review", { description: "Grok's" }), skill("aside", "review", { description: "Aside's" }), skill("kimi", "review", { description: "Kimi's" })];

let host: HTMLDivElement;
let root: Root;
beforeEach(() => {
  __resetComposerTriggerCachesForTests();
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  document.querySelectorAll("body > [data-v1-portal]").forEach((el) => el.remove());
  vi.restoreAllMocks();
});

function openMenu(items: ReadonlyArray<ComposerTriggerItem>, triggerKind: "skill" | "slash-command" = "skill"): void {
  act(() => root.render(createElement(ComposerTriggerMenu, {
    open: true, triggerKind, items, highlightedIndex: 0, isLoading: false, emptyMessage: "", onHighlightIndex: () => {}, onSelect: () => {}, onDismiss: () => {},
  })));
}
const row = (id: string) => document.querySelector<HTMLElement>("[data-composer-item-id=" + JSON.stringify(id) + "]");

describe("skills of several harnesses in one menu", () => {
  it("lists same-named skills of different harnesses under their own keys in $ and @", () => {
    const errors = vi.spyOn(console, "error").mockImplementation(() => {});
    const typed = buildSkillTriggerItems({ ...BASE, catalogSkills: REVIEWS, providerDriver: "aside", query: "review" });
    expect(typed.map((item) => [item.category, item.description])).toEqual([["Skills", "Aside's"], ["Other harnesses", "Grok's"], ["Other harnesses", "Kimi's"]]);
    expect(new Set(typed.map((item) => item.id)).size).toBe(3);
    openMenu(typed);
    expect(errors.mock.calls.filter(([message]) => String(message).includes("same key"))).toEqual([]);

    const mentions = buildUnifiedAtMentionItems({
      ...BASE, locale: "en", rawQuery: "skill:review", cwd: null, threadId: null, pathEntries: [], browserTabs: null, cards: null, providers: null,
      catalogSkills: REVIEWS, providerDriver: "aside", computerUseTargets: null,
    });
    expect(mentions.map((item) => item.description).sort()).toEqual(["Aside's", "Grok's", "Kimi's"]);
    expect(new Set(mentions.map((item) => item.id)).size).toBe(3);
  });

  it("opens and closes each other harness's group on its own", () => {
    const build = (expanded: ReadonlyArray<string>) =>
      buildSkillTriggerItems({ ...BASE, catalogSkills: REVIEWS, providerDriver: "codex", query: "", expandedOtherHarnesses: new Set(expanded) });
    const closed = build([]);
    expect(closed.map((item) => [item.kind, item.label])).toEqual([["skill-harness-group", "Aside"], ["skill-harness-group", "Grok"], ["skill-harness-group", "Kimi"]]);
    expect(build(["grok"]).map((item) => item.description)).toEqual(["1 skill", "1 skill", "Grok's", "1 skill"]);
  });
});

describe("/ menu", () => {
  const names = (items: ReturnType<typeof buildSlashMenuItems>) =>
    items.flatMap((item) => (item.kind === "provider-slash-command" ? [item.label] : item.kind === "skill" ? ["$" + item.name + "@" + item.zone] : []));

  it.each(["ship", "/ship", "skill:ship", "SHIP", "release-kit:ship"])("lists a skill once when its harness also reports the command %j", (name) => {
    const catalogSkills = [skill("grok", "ship", { pluginName: "release-kit" })];
    const items = buildSlashMenuItems({ ...SLASH, query: "", catalogSkills, providerDriver: "grok", providerSlashCommands: [{ name }, { name: "compact" }] });
    expect(names(items)).toEqual(["/compact", "$ship@available"]);
  });

  it("keeps the thread's own command over another harness's skill of that name", () => {
    const catalogSkills = [skill("grok", "ship"), skill("pi", "deploy")];
    const build = (query: string) => names(buildSlashMenuItems({ ...SLASH, query, catalogSkills, providerDriver: "pi", providerSlashCommands: [{ name: "ship" }] }));
    expect(build("")).toEqual(["/ship", "$deploy@available"]);
    expect(build("ship")).toEqual(["/ship"]);
    expect(build("deploy")).toEqual(["$deploy@available"]);
  });
});

describe("skill rows", () => {
  it("names the harness, the plugin and how many other places have the same skill", () => {
    const catalogSkills = [
      skill("grok", "ship", { description: "Ship it", pluginName: "release-kit", alsoIn: ["codex", "agents"], alsoInHarnesses: ["codex", "kimi"] }),
      skill("grok", "plain", { description: "Plain" }),
    ];
    openMenu(buildSkillTriggerItems({ ...BASE, catalogSkills, providerDriver: "grok", query: "" }));
    const ship = row("skill:catalog:agents@grok:ship");
    expect(ship?.querySelector("[data-skill-source-badge=grok]")?.textContent).toContain("Grok");
    expect(ship?.querySelector("[data-skill-plugin]")?.textContent).toBe("release-kit");
    const more = ship?.querySelector("[data-skill-also-in]");
    expect(more?.textContent).toContain("+2");
    expect(more?.textContent).toContain("also in Codex, Kimi");
    const plain = row("skill:catalog:agents@grok:plain");
    expect(plain).not.toBeNull();
    expect(plain?.querySelector("[data-skill-plugin], [data-skill-also-in]")).toBeNull();
  });
});

describe("the harness of a registry thread", () => {
  const entry = (instanceId: string, acpAgentId: string) => ({ instanceId, driver: "acpRegistry", acpAgentId, enabled: true, probe: { status: "ready", models: [] } }) as unknown as ServerProviderEntry;
  const providers = [entry("acp-kimi-code", "kimi-code"), entry("acp-omp", "omp")];
  const card = (instanceId: string, agentId: string) =>
    ({ id: "t", title: "t", kind: "user", engine: { providerInstanceId: instanceId, modelSelection: { instanceId, model: "m" } }, engineRef: { driver: { acpRegistry: { agentId } }, id: "s" } }) as unknown as ThreadCard;
  const catalog = [skill("kimi", "k"), skill("omp", "o")];

  function available(input: Partial<Parameters<typeof useComposerTriggerSources>[0]>): ReadonlyArray<string> {
    let items: ReadonlyArray<ComposerTriggerItem> = [];
    function Probe() {
      ({ items } = useComposerTriggerSources({
        trigger: { kind: "skill", query: "", rangeStart: 0, rangeEnd: 1 }, cwd: null, threadId: "t", sideChatAvailable: false, canFork: false,
        providerDriver: "acpRegistry", providers, composerSkillsOverride: catalog, ...input,
      }));
      return null;
    }
    act(() => root.render(createElement(Probe)));
    return items.flatMap((item) => (item.kind === "skill" && item.zone === "available" ? [item.name] : []));
  }

  it("is the agent of the instance the thread uses", () => {
    expect(available({ cardsOverride: { t: card("acp-omp", "omp") } })).toEqual(["o"]);
  });
  it("is read from the list of the machine the thread runs on, before its first session too", () => {
    const remote = { ...card("acp-omp", "omp"), machine: { nodeId: "n1", name: "mini" }, engineRef: null } as unknown as ThreadCard;
    expect(available({ cardsOverride: { t: remote } })).toEqual(["o"]);
  });
  it("is the agent the thread last ran when its instance is not in the list", () => {
    expect(available({ cardsOverride: { t: card("acp-gone", "kimi-code") } })).toEqual(["k"]);
  });
  it("is the only registry agent there is for a new thread, and unknown with several", () => {
    expect(available({ threadId: null, providers: providers.slice(1) })).toEqual(["o"]);
    expect(available({ threadId: null })).toEqual([]);
  });
});
