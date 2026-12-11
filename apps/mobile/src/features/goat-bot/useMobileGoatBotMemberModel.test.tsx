import {
  DEFAULT_SERVER_SETTINGS,
  ProviderDriverKind,
  ProviderInstanceId,
  type ServerProvider,
} from "@goat2/contracts";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const codex = ProviderInstanceId.make("codex");
const multiProviderSpecs = [
  { id: "codex", driver: "codex", slug: "luna", name: "GPT-6-Luna" },
  { id: "claudeAgent", driver: "claudeAgent", slug: "claude-opus-5-5", name: "Claude Opus 5.5" },
  { id: "antigravity", driver: "antigravity", slug: "gemini-3.5-pro", name: "Gemini 3.5 Pro" },
  { id: "grok", driver: "grok", slug: "grok-code", name: "Grok Code" },
  { id: "cursor", driver: "cursor", slug: "composer-2", name: "Composer 2" },
  { id: "opencode", driver: "opencode", slug: "openai/gpt-5", name: "GPT-5 (OpenAI)" },
  { id: "pi", driver: "pi", slug: "default", name: "Pi settings model" },
] as const;
const state = vi.hoisted(() => ({
  supported: true,
  permitted: true,
  run: vi.fn(async (..._args: unknown[]) => ({ _tag: "Success" as string })),
  alert: vi.fn(),
  connected: true,
  multiProviders: false,
}));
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
const allProviders: ServerProvider[] = multiProviderSpecs.map((spec) => ({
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
  multiProviderSpecs.map((spec) => [
    spec.id,
    { driver: ProviderDriverKind.make(spec.driver), enabled: true, config: {} },
  ]),
);

vi.mock("react-native", () => ({ Alert: { alert: state.alert } }));
vi.mock("@effect/atom-react", () => ({ useAtomValue: () => state.permitted }));
vi.mock("../../state/atom-registry", () => ({ appAtomRegistry: {} }));
vi.mock("./goatBotComputerLink", () => ({
  useGoatBotComputerConnected: () => state.connected,
  goatBotComputerConnectedNow: () => state.connected,
}));
vi.mock("../../state/channels", () => ({
  channelEnvironment: { updateBot: { permissionAtom: () => "permission" } },
}));
vi.mock("@goat2/client-runtime/state/runtime", () => ({
  runAtomCommand: state.run,
  squashAtomCommandFailure: () => new Error("The bot is gone."),
}));
vi.mock("../../state/environments", () => ({
  useEnvironments: () => ({
    environments: [{ environmentId: "env", label: "Studio" }],
    presentationById: new Map([
      [
        "env",
        {
          serverConfig: {
            environment: { capabilities: { goatBotMemberModelEdit: state.supported } },
          },
        },
      ],
    ]),
  }),
}));
vi.mock("../../state/entities", () => ({
  useEnvironmentServerConfig: () => ({
    settings: {
      ...DEFAULT_SERVER_SETTINGS,
      ...(state.multiProviders ? { providerInstances: enabledInstances } : {}),
      defaultModelSelection: { instanceId: codex, model: "luna" },
    },
    providers: state.multiProviders ? allProviders : [provider],
  }),
}));
import {
  useMobileGoatBotMemberModelMenu,
  type MobileGoatBotMemberModelMenu,
} from "./useMobileGoatBotMemberModel";

const research = {
  botId: "research",
  environmentId: "env",
  name: "Research",
  defaultModelSelection: null,
} as unknown as Parameters<typeof useMobileGoatBotMemberModelMenu>[0];

it("saves an explicit inherited model with effort and refuses stale offline writes", async () => {
  state.supported = true;
  state.permitted = true;
  state.connected = true;
  state.run.mockClear();
  const menu = await menuOf();
  expect(state.run).not.toHaveBeenCalled();
  const selection = { instanceId: codex, model: "luna", options: [{ id: "reasoningEffort", value: "high" }] };
  const save = (menu as unknown as { selectSelection: (s: unknown) => void }).selectSelection;
  await act(async () => save(selection));
  expect(state.run).toHaveBeenCalledWith({}, expect.anything(), { environmentId: "env", input: { botId: "research", defaultModelSelection: selection } });
  state.run.mockClear();
  state.connected = false;
  await act(async () => save(selection));
  expect(state.run).not.toHaveBeenCalled();
  state.connected = true;
});

async function menuOf(): Promise<MobileGoatBotMemberModelMenu> {
  let menu: MobileGoatBotMemberModelMenu | null = null;
  function Probe(props: { readonly onRead: (value: typeof menu) => void }) {
    props.onRead(useMobileGoatBotMemberModelMenu(research, "Goaty"));
    return null;
  }
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<Probe onRead={(value) => (menu = value)} />));
  await act(async () => root.unmount());
  if (menu === null) throw new Error("The menu did not render.");
  return menu;
}

it("sends a member's new model where the server takes it, and says when that failed", async () => {
  state.supported = true;
  state.permitted = true;
  state.run.mockClear();
  const menu = await menuOf();
  expect(menu).toMatchObject({ label: "GPT-6-Luna", canChange: true, title: "Research's model" });
  menu.select("same");
  expect(state.run).not.toHaveBeenCalled();
  state.run.mockResolvedValueOnce({ _tag: "Failure" });
  await act(async () => menu.select("codex:astra"));
  expect(state.run).toHaveBeenCalledWith({}, expect.anything(), {
    environmentId: "env",
    input: { botId: "research", defaultModelSelection: { instanceId: codex, model: "astra" } },
  });
  expect(state.alert).toHaveBeenCalledWith("Couldn't change Research's model", expect.any(String));
});

it("shows the model read-only, with the reason, on an older server or without permission", async () => {
  state.run.mockClear();
  state.supported = false;
  const older = await menuOf();
  expect(older).toMatchObject({
    label: "GPT-6-Luna",
    canChange: false,
    title: "Update GOAT on Research's computer to change its model",
  });
  older.select("codex:astra");
  state.supported = true;
  state.permitted = false;
  const viewer = await menuOf();
  expect(viewer).toMatchObject({ canChange: false, title: "You can't change Research's model" });
  viewer.select("codex:astra");
  expect(state.run).not.toHaveBeenCalled();
  state.permitted = true;
});

it("offers no model change while the member's computer is offline, and a menu opened before sends nothing", async () => {
  state.supported = true;
  state.permitted = true;
  state.connected = true;
  state.run.mockClear();
  const opened = await menuOf();
  state.connected = false;
  const offline = await menuOf();
  expect(offline).toMatchObject({
    canChange: false,
    title:
      "Last read from Studio, so Research's model may be out of date. Changes need it connected.",
  });
  state.alert.mockClear();
  opened.select("codex:astra");
  expect(state.run).not.toHaveBeenCalled();
  // Refused, and the person is told why, as the other bot changes do.
  expect(state.alert).toHaveBeenCalledExactlyOnceWith(
    "Couldn't change Research's model",
    "Research's computer isn't connected.",
  );
  state.connected = true;
  const back = await menuOf();
  expect(back.canChange).toBe(true);
});

it("switches a member bot across Codex, Claude, Antigravity, Grok, Cursor, OpenCode, and Pi via updateBot", async () => {
  state.supported = true;
  state.permitted = true;
  state.connected = true;
  state.multiProviders = true;
  state.run.mockClear();
  state.alert.mockClear();
  try {
    for (const spec of multiProviderSpecs) {
      const menu = await menuOf();
      expect(menu.canChange).toBe(true);
      await act(async () => menu.select(`${spec.id}:${spec.slug}`));
      expect(state.run).toHaveBeenLastCalledWith({}, expect.anything(), {
        environmentId: "env",
        input: {
          botId: "research",
          defaultModelSelection: {
            instanceId: ProviderInstanceId.make(spec.id),
            model: spec.slug,
          },
        },
      });
    }
    expect(state.run).toHaveBeenCalledTimes(multiProviderSpecs.length);
    expect(state.alert).not.toHaveBeenCalled();
  } finally {
    state.multiProviders = false;
  }
});
