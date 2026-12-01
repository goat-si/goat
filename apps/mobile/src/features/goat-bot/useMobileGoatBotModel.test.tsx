// @vitest-environment jsdom
import {
  DEFAULT_SERVER_SETTINGS,
  EnvironmentId,
  ProviderDriverKind,
  ProviderInstanceId,
  type ServerProvider,
  type ServerSettings,
} from "@goat/contracts";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const envId = EnvironmentId.make("env-home");
const codex = ProviderInstanceId.make("codex");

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
    { driver: ProviderDriverKind.make(spec.driver), enabled: true, config: {} },
  ]),
);

const harness = vi.hoisted(() => ({
  updateSettings: vi.fn(async (..._args: unknown[]) => ({ _tag: "Success" as string })),
  alert: vi.fn(),
  canWrite: true,
  selection: null as ServerSettings["goatBotModelSelection"],
}));

vi.mock("react-native", () => ({ Alert: { alert: harness.alert } }));
vi.mock("../../state/server", () => ({ serverEnvironment: { updateSettings: "updateSettings" } }));
vi.mock("../../state/session", () => ({ readEnvironmentScope: () => harness.canWrite }));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: () => harness.updateSettings,
}));
vi.mock("./useMobileBotRoster", () => ({
  useMobileGoatBotMember: () => ({ main: { name: "GOAT Bot" } }),
}));
vi.mock("./useMobileGoatBotHomeSettings", () => ({
  useMobileGoatBotHomeSettings: () => ({
    resolution: {
      state: "claimed",
      homeConnected: true,
      claim: { environmentId: envId },
    },
    writableIds: harness.canWrite ? new Set([envId]) : new Set(),
  }),
}));
vi.mock("../../state/entities", () => ({
  useEnvironmentServerConfig: () => ({
    settings: {
      ...DEFAULT_SERVER_SETTINGS,
      providerInstances: enabledInstances,
      defaultModelSelection: { instanceId: codex, model: "luna" },
      goatBotModelSelection: harness.selection,
    },
    providers: allProviders,
  }),
}));

import { useMobileGoatBotModelMenu } from "./useMobileGoatBotModel";

type MainMenu = NonNullable<ReturnType<typeof useMobileGoatBotModelMenu>>;

async function renderMenu(): Promise<MainMenu> {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  let menu: MainMenu | null = null;
  function Probe() {
    menu = useMobileGoatBotModelMenu();
    return null;
  }
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<Probe />));
  await act(async () => root.unmount());
  if (menu === null) throw new Error("Main bot model menu did not render.");
  return menu;
}

it("switches the main bot across Codex, Claude, Antigravity, Grok, Cursor, OpenCode, and Pi via settings patch", async () => {
  harness.canWrite = true;
  harness.selection = null;
  harness.updateSettings.mockClear();
  harness.alert.mockClear();

  for (const spec of providerSpecs) {
    const menu = await renderMenu();
    expect(menu.disabled).toBe(false);
    await act(async () => menu.select(`${spec.id}:${spec.slug}`));
    expect(harness.updateSettings).toHaveBeenLastCalledWith({
      environmentId: envId,
      input: {
        patch: {
          goatBotModelSelection: {
            instanceId: ProviderInstanceId.make(spec.id),
            model: spec.slug,
          },
        },
      },
    });
  }

  // Switching back to Automatic clears goatBotModelSelection.
  harness.selection = {
    instanceId: ProviderInstanceId.make("claudeAgent"),
    model: "claude-opus-5-5",
  };
  const claudeMenu = await renderMenu();
  expect(claudeMenu.label).toBe("Claude Opus 5.5");
  await act(async () => claudeMenu.select("automatic"));
  expect(harness.updateSettings).toHaveBeenLastCalledWith({
    environmentId: envId,
    input: { patch: { goatBotModelSelection: null } },
  });
  expect(harness.alert).not.toHaveBeenCalled();
});

it("alerts when saving a main bot provider switch fails", async () => {
  harness.canWrite = true;
  harness.selection = null;
  harness.updateSettings.mockClear();
  harness.alert.mockClear();
  harness.updateSettings.mockResolvedValueOnce({ _tag: "Failure" });

  const menu = await renderMenu();
  await act(async () => menu.select("grok:grok-code"));
  expect(harness.alert).toHaveBeenCalledWith(
    "Couldn't change GOAT Bot's model",
    "Try again in a moment.",
  );
});
