import {
  DEFAULT_SERVER_SETTINGS,
  ProviderDriverKind,
  ProviderInstanceId,
  type ServerProvider,
  type ServerSettings,
} from "@goat2/contracts";
import { deriveGoatBotModelSettings } from "@goat2/client-runtime/goatBot";
import { describe, expect, it } from "vite-plus/test";

import {
  goatBotMemberModelChoice,
  goatBotMemberModelMenu,
  goatBotModelMenu,
  goatBotModelMenuPatch,
} from "./goatBotModelMenu";

const codex = ProviderInstanceId.make("codex");
const provider: ServerProvider = {
  instanceId: codex,
  driver: ProviderDriverKind.make("codex"),
  enabled: true,
  installed: true,
  version: "1.0.0",
  status: "ready",
  auth: { status: "authenticated" },
  checkedAt: "2026-01-01T00:00:00.000Z",
  models: [
    { slug: "luna", name: "GPT-6-Luna", isCustom: false, isDefault: true, capabilities: null },
    { slug: "astra", name: "GPT-6-Astra", isCustom: false, capabilities: null },
  ],
  slashCommands: [],
  skills: [],
};

function state(goatBotModelSelection: ServerSettings["goatBotModelSelection"]) {
  return deriveGoatBotModelSettings({
    settings: {
      ...DEFAULT_SERVER_SETTINGS,
      defaultModelSelection: { instanceId: codex, model: "luna" },
      goatBotModelSelection,
    },
    providers: [provider],
  });
}

describe("goatBotModelMenu", () => {
  it("shows the automatic model and marks Automatic", () => {
    const menu = goatBotModelMenu(state(null));
    expect(menu.label).toBe("GPT-6-Luna");
    expect(menu.accessibilityLabel).toBe("GOAT Bot model: GPT-6-Luna (automatic)");
    expect(menu.items.filter((item) => item.selected).map((item) => item.title)).toEqual([
      "Automatic",
    ]);
  });

  it("marks a chosen model and offers Automatic to go back", () => {
    const chosen = state({ instanceId: codex, model: "astra" });
    const menu = goatBotModelMenu(chosen);
    expect(menu.label).toBe("GPT-6-Astra");
    expect(menu.items.filter((item) => item.selected).map((item) => item.title)).toEqual([
      "GPT-6-Astra",
    ]);
    expect(goatBotModelMenuPatch(chosen, "automatic")).toEqual({ goatBotModelSelection: null });
  });

  it("names a renamed bot in the menu's accessible name", () => {
    expect(goatBotModelMenu(state(null), "Goaty").accessibilityLabel).toBe(
      "Goaty model: GPT-6-Luna (automatic)",
    );
  });

  it("infers provider driver and formats raw slugs cleanly before the provider catalog arrives", () => {
    const customClaude = ProviderInstanceId.make("work-claude");
    const settings: ServerSettings = {
      ...DEFAULT_SERVER_SETTINGS,
      providerInstances: {
        [customClaude]: {
          driver: ProviderDriverKind.make("claudeAgent"),
          enabled: true,
          config: {},
        },
      },
      defaultModelSelection: { instanceId: customClaude, model: "openrouter/anthropic/claude-opus-5-5" },
      goatBotModelSelection: { instanceId: customClaude, model: "openrouter/anthropic/claude-opus-5-5" },
    };
    const cold = deriveGoatBotModelSettings({ settings, providers: [] });
    const menu = goatBotModelMenu(cold, "GOAT Bot", settings.providerInstances);
    expect(menu.provider).toBe("claudeAgent");
    expect(menu.label).toBe("Claude Opus 5.5");

    const builtinSettings: ServerSettings = {
      ...DEFAULT_SERVER_SETTINGS,
      defaultModelSelection: { instanceId: codex, model: "gpt-5-codex" },
      goatBotModelSelection: { instanceId: codex, model: "gpt-5-codex" },
    };
    const coldBuiltin = deriveGoatBotModelSettings({ settings: builtinSettings, providers: [] });
    const builtinMenu = goatBotModelMenu(coldBuiltin, "GOAT Bot");
    expect(builtinMenu.provider).toBe("codex");
    expect(builtinMenu.label).toBe("GPT-5-Codex");
  });
});

describe("goatBotModelMenuPatch", () => {
  it("pins a model picked while automatic, even the one Automatic resolves to", () => {
    expect(goatBotModelMenuPatch(state(null), "codex:luna")).toEqual({
      goatBotModelSelection: { instanceId: codex, model: "luna" },
    });
  });

  it("changes nothing for the choice already in effect or an unknown one", () => {
    expect(goatBotModelMenuPatch(state(null), "automatic")).toBeNull();
    expect(
      goatBotModelMenuPatch(state({ instanceId: codex, model: "astra" }), "codex:astra"),
    ).toBeNull();
    expect(goatBotModelMenuPatch(state(null), "codex:gone")).toBeNull();
  });
});

describe("a member bot's header model", () => {
  const main = state({ instanceId: codex, model: "astra" });

  it("shows the main bot's model while the member has none of its own", () => {
    const menu = goatBotMemberModelMenu(
      main,
      { name: "Research", defaultModelSelection: null },
      "Goaty",
    );
    expect(menu.label).toBe("GPT-6-Astra");
    expect(menu.accessibilityLabel).toBe("Research model: GPT-6-Astra (same as Goaty)");
    expect(menu.items.filter((item) => item.selected).map((item) => item.title)).toEqual([
      "Same as Goaty",
    ]);
  });

  it("shows the member's own model, and its slug when that model is not ready", () => {
    const own = goatBotMemberModelMenu(
      main,
      { name: "Research", defaultModelSelection: { instanceId: codex, model: "luna" } },
      "Goaty",
    );
    expect(own.label).toBe("GPT-6-Luna");
    expect(own.accessibilityLabel).toBe("Research model: GPT-6-Luna");
    expect(own.items.filter((item) => item.selected).map((item) => item.title)).toEqual([
      "GPT-6-Luna",
    ]);
    const gone = goatBotMemberModelMenu(
      main,
      { name: "Research", defaultModelSelection: { instanceId: codex, model: "retired" } },
      "Goaty",
    );
    expect(gone.label).toBe("retired");
    expect(gone.items.some((item) => item.selected)).toBe(false);
  });

  it("sends a picked model, null to go back to the main bot's, and nothing for the current one", () => {
    const luna = { instanceId: codex, model: "luna" };
    expect(goatBotMemberModelChoice(main, null, "codex:luna")).toEqual(luna);
    expect(goatBotMemberModelChoice(main, luna, "same")).toBeNull();
    expect(goatBotMemberModelChoice(main, null, "same")).toBeUndefined();
    expect(goatBotMemberModelChoice(main, luna, "codex:luna")).toBeUndefined();
    expect(goatBotMemberModelChoice(main, null, "codex:gone")).toBeUndefined();
  });
});

describe("multi-provider bot model menus (Codex, Claude, Antigravity, Grok, Cursor, OpenCode, Pi)", () => {
  const providerSpecs = [
    { id: "codex", driver: "codex", slug: "luna", name: "GPT-6-Luna" },
    { id: "claudeAgent", driver: "claudeAgent", slug: "claude-opus-5-5", name: "Claude Opus 5.5" },
    { id: "antigravity", driver: "antigravity", slug: "gemini-3.5-pro", name: "Gemini 3.5 Pro" },
    { id: "grok", driver: "grok", slug: "grok-code", name: "Grok Code" },
    { id: "cursor", driver: "cursor", slug: "composer-2", name: "Composer 2" },
    { id: "opencode", driver: "opencode", slug: "openai/gpt-5", name: "GPT-5 (OpenAI)" },
    { id: "pi", driver: "pi", slug: "default", name: "Pi settings model" },
  ] as const;

  const allProviders: ServerProvider[] = providerSpecs.map((spec) => ({
    instanceId: ProviderInstanceId.make(spec.id),
    driver: ProviderDriverKind.make(spec.driver),
    enabled: true,
    installed: true,
    version: "1.0.0",
    status: "ready",
    auth: { status: "authenticated" },
    checkedAt: "2026-01-01T00:00:00.000Z",
    models: [
      { slug: spec.slug, name: spec.name, isCustom: false, isDefault: true, capabilities: null },
    ],
    slashCommands: [],
    skills: [],
  }));

  const enabledInstances = Object.fromEntries(
    providerSpecs.map((spec) => [
      spec.id,
      {
        driver: ProviderDriverKind.make(spec.driver),
        enabled: true,
        config: {},
      },
    ]),
  );

  function multiState(goatBotModelSelection: ServerSettings["goatBotModelSelection"]) {
    return deriveGoatBotModelSettings({
      settings: {
        ...DEFAULT_SERVER_SETTINGS,
        providerInstances: enabledInstances,
        defaultModelSelection: { instanceId: codex, model: "luna" },
        goatBotModelSelection,
      },
      providers: allProviders,
    });
  }

  it("offers all seven enabled providers in the main bot menu and patches cleanly across providers", () => {
    const initial = multiState(null);
    const menu = goatBotModelMenu(initial);
    expect(menu.items.map((item) => item.id)).toEqual([
      "automatic",
      ...providerSpecs.map((spec) => `${spec.id}:${spec.slug}`),
    ]);

    for (const spec of providerSpecs) {
      const key = `${spec.id}:${spec.slug}`;
      expect(goatBotModelMenuPatch(initial, key)).toEqual({
        goatBotModelSelection: {
          instanceId: ProviderInstanceId.make(spec.id),
          model: spec.slug,
        },
      });
      const chosen = multiState({
        instanceId: ProviderInstanceId.make(spec.id),
        model: spec.slug,
      });
      const chosenMenu = goatBotModelMenu(chosen);
      expect(chosenMenu.label).toBe(spec.name);
      expect(chosenMenu.items.filter((item) => item.selected).map((item) => item.id)).toEqual([
        key,
      ]);
      expect(goatBotModelMenuPatch(chosen, "automatic")).toEqual({
        goatBotModelSelection: null,
      });
    }
  });

  it("offers all seven enabled providers in a member bot menu and switches between them", () => {
    const main = multiState({
      instanceId: ProviderInstanceId.make("claudeAgent"),
      model: "claude-opus-5-5",
    });

    for (const spec of providerSpecs) {
      const key = `${spec.id}:${spec.slug}`;
      const expected = {
        instanceId: ProviderInstanceId.make(spec.id),
        model: spec.slug,
      };
      expect(goatBotMemberModelChoice(main, null, key)).toEqual(expected);
      const memberMenu = goatBotMemberModelMenu(
        main,
        { name: "Research", defaultModelSelection: expected },
        "Goaty",
      );
      expect(memberMenu.label).toBe(spec.name);
      expect(memberMenu.items.filter((item) => item.selected).map((item) => item.id)).toEqual([
        key,
      ]);
      expect(goatBotMemberModelChoice(main, expected, "same")).toBeNull();
    }
  });
});

describe("the model a chat's next turn uses", () => {
  it("is the main bot's chosen model with its provider's name, and none while it follows Automatic", () => {
    expect(goatBotModelMenu(state(null)).next).toBeNull();
    expect(goatBotModelMenu(state({ instanceId: codex, model: "astra" })).next).toEqual({
      selection: { instanceId: codex, model: "astra" },
      providerLabel: "Codex",
    });
  });

  it("is a member's own model, and follows the main bot otherwise", () => {
    const chosen = state({ instanceId: codex, model: "astra" });
    const claude = { instanceId: ProviderInstanceId.make("claudeAgent"), model: "sonnet" };
    expect(goatBotMemberModelMenu(chosen, { name: "Scout", defaultModelSelection: claude }, "GOAT Bot").next).toEqual({
      selection: claude,
      providerLabel: "claudeAgent",
    });
    // On the main bot's model, the main bot's own menu says which (see goatBotModelPillMenu).
    expect(goatBotMemberModelMenu(chosen, { name: "Scout", defaultModelSelection: null }, "GOAT Bot")).toMatchObject({
      followsMain: true,
      next: null,
    });
  });
});
