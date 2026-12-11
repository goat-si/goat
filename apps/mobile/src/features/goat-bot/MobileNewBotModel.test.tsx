// @vitest-environment jsdom
import {
  DEFAULT_SERVER_SETTINGS,
  EnvironmentId,
  ProviderDriverKind,
  ProviderInstanceId,
  type ModelSelection,
  type ServerProvider,
} from "@goat2/contracts";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const envId = EnvironmentId.make("env-1");

const providerSpecs = [
  {
    id: "codex",
    driver: "codex",
    slug: "gpt-6.1-sol",
    name: "GPT-6.1 Sol",
    capabilities: {
      optionDescriptors: [
        {
          type: "select" as const,
          id: "reasoningEffort",
          label: "Effort",
          currentValue: "medium",
          options: [
            { id: "low", label: "Low" },
            { id: "medium", label: "Medium", isDefault: true },
            { id: "high", label: "High" },
          ],
        },
      ],
    },
  },
  {
    id: "claudeAgent",
    driver: "claudeAgent",
    slug: "claude-opus-5-5",
    name: "Claude Opus 5.5",
    capabilities: {
      optionDescriptors: [
        {
          type: "select" as const,
          id: "effort",
          role: "reasoning" as const,
          label: "Effort",
          currentValue: "medium",
          options: [
            { id: "low", label: "Low" },
            { id: "medium", label: "Medium", isDefault: true },
            { id: "high", label: "High" },
            { id: "max", label: "Max" },
          ],
        },
      ],
    },
  },
  { id: "antigravity", driver: "antigravity", slug: "gemini-3.5-pro", name: "Gemini 3.5 Pro", capabilities: null },
  { id: "grok", driver: "grok", slug: "grok-code", name: "Grok Code", capabilities: null },
  { id: "cursor", driver: "cursor", slug: "composer-2", name: "Composer 2", capabilities: null },
  { id: "opencode", driver: "opencode", slug: "openai/gpt-5", name: "GPT-5 (OpenAI)", capabilities: null },
  { id: "pi", driver: "pi", slug: "default", name: "Pi settings model", capabilities: null },
] as const;

const allProviders: ServerProvider[] = providerSpecs.map((spec) => ({
  instanceId: ProviderInstanceId.make(spec.id),
  driver: ProviderDriverKind.make(spec.driver),
  enabled: true,
  installed: true,
  version: "1.0.0",
  status: "ready",
  auth: { status: "authenticated" },
  checkedAt: "2026-12-01T00:00:00.000Z",
  models: [
    {
      slug: spec.slug,
      name: spec.name,
      isCustom: false,
      isDefault: true,
      capabilities: spec.capabilities,
    },
  ],
  slashCommands: [],
  skills: [],
}));

// What the providers' last check said; a test may sign one out.
let providersNow: ServerProvider[] = allProviders;

const enabledInstances = Object.fromEntries(
  providerSpecs.map((spec) => [
    spec.id,
    { driver: ProviderDriverKind.make(spec.driver), enabled: true, config: {} },
  ]),
);

vi.mock("react-native", () => ({
  View: (props: {
    children?: ReactNode;
    accessibilityRole?: string;
    accessibilityLabel?: string;
  }) => (
    <div role={props.accessibilityRole} aria-label={props.accessibilityLabel}>
      {props.children}
    </div>
  ),
  Pressable: (props: {
    children?: ReactNode;
    onPress?: () => void;
    accessibilityRole?: string;
    accessibilityLabel?: string;
    accessibilityState?: { selected?: boolean; checked?: boolean };
  }) => (
    <button
      role={props.accessibilityRole}
      aria-label={props.accessibilityLabel}
      aria-selected={props.accessibilityState?.selected}
      aria-checked={props.accessibilityState?.checked}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode }) => <span data-app-text="true">{props.children}</span>,
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <svg data-symbol={props.name} />,
}));

vi.mock("../../state/entities", () => ({
  useEnvironmentServerConfig: () => ({
    settings: {
      ...DEFAULT_SERVER_SETTINGS,
      providerInstances: enabledInstances,
      defaultModelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-6.1-sol" },
    },
    providers: providersNow,
  }),
}));

import { MobileNewBotModel } from "./MobileNewBotModel";

it("lists all seven enabled providers and lets the user choose a non-Codex model", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const onChange = vi.fn();
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () =>
    root.render(<MobileNewBotModel environmentId={envId} model={null} onChange={onChange} />),
  );

  const buttons = [...container.querySelectorAll<HTMLButtonElement>('button[role="radio"]')];
  const labels = buttons.map((b) => b.textContent ?? "");
  for (const spec of providerSpecs) {
    expect(labels.some((text) => text.includes(spec.name)), spec.name).toBe(true);
  }

  const claudeBtn = buttons.find((b) => b.textContent?.includes("Claude Opus 5.5"));
  expect(claudeBtn).toBeDefined();
  await act(async () => claudeBtn!.click());
  expect(onChange).toHaveBeenCalledWith({
    instanceId: ProviderInstanceId.make("claudeAgent"),
    model: "claude-opus-5-5",
  });
  await act(async () => root.unmount());
});

it("renders the reasoning effort selector for models with reasoningEffort descriptors and updates options", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const onChange = vi.fn();
  const current: ModelSelection = {
    instanceId: ProviderInstanceId.make("codex"),
    model: "gpt-6.1-sol",
    options: [{ id: "reasoningEffort", value: "medium" }],
  };
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () =>
    root.render(<MobileNewBotModel environmentId={envId} model={current} onChange={onChange} />),
  );

  const highBtn = [...container.querySelectorAll<HTMLButtonElement>('button[role="radio"]')].find(
    (b) => b.textContent?.trim() === "High",
  );
  expect(highBtn).toBeDefined();
  await act(async () => highBtn!.click());
  expect(onChange).toHaveBeenCalledWith({
    instanceId: ProviderInstanceId.make("codex"),
    model: "gpt-6.1-sol",
    options: [{ id: "reasoningEffort", value: "high" }],
  });
  await act(async () => root.unmount());
});

it("renders the reasoning effort selector for Claude models using role=reasoning / id=effort", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const onChange = vi.fn();
  const current: ModelSelection = {
    instanceId: ProviderInstanceId.make("claudeAgent"),
    model: "claude-opus-5-5",
    options: [{ id: "effort", value: "medium" }],
  };
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () =>
    root.render(<MobileNewBotModel environmentId={envId} model={current} onChange={onChange} />),
  );

  const maxBtn = [...container.querySelectorAll<HTMLButtonElement>('button[role="radio"]')].find(
    (b) => b.textContent?.trim() === "Max",
  );
  expect(maxBtn).toBeDefined();
  await act(async () => maxBtn!.click());
  expect(onChange).toHaveBeenCalledWith({
    instanceId: ProviderInstanceId.make("claudeAgent"),
    model: "claude-opus-5-5",
    options: [{ id: "effort", value: "max" }],
  });
  await act(async () => root.unmount());
});

it("uses vector checkmarks (no raw checkmark character), groups by provider, and shows Automatic for the main bot", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const onChange = vi.fn();
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () =>
    root.render(
      <MobileNewBotModel environmentId={envId} model={null} onChange={onChange} isMainBot />,
    ),
  );

  expect(container.textContent).not.toContain("✓");
  expect(container.querySelector('svg[data-symbol="checkmark"]')).not.toBeNull();
  const automaticBtn = container.querySelector<HTMLButtonElement>(
    'button[role="radio"][aria-label="Automatic"]',
  );
  expect(automaticBtn).not.toBeNull();
  expect(automaticBtn?.getAttribute("aria-selected")).toBe("true");
  expect(automaticBtn?.getAttribute("aria-checked")).toBe("true");
  expect(container.textContent).not.toContain("Same as");
  expect(container.querySelector('[role="radiogroup"][aria-label="Model"]')).not.toBeNull();
  expect(container.querySelectorAll('span[data-app-text="true"]').length).toBeGreaterThan(0);
  await act(async () => root.unmount());
});

it("exposes radiogroup containers for both model and effort selectors", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const onChange = vi.fn();
  const current: ModelSelection = {
    instanceId: ProviderInstanceId.make("codex"),
    model: "gpt-6.1-sol",
    options: [{ id: "reasoningEffort", value: "medium" }],
  };
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () =>
    root.render(<MobileNewBotModel environmentId={envId} model={current} onChange={onChange} />),
  );

  const modelGroup = container.querySelector('[role="radiogroup"][aria-label="Model"]');
  const effortGroup = container.querySelector('[role="radiogroup"][aria-label="Effort"]');
  expect(modelGroup).not.toBeNull();
  expect(effortGroup).not.toBeNull();
  expect(modelGroup?.querySelectorAll('button[role="radio"]').length).toBeGreaterThan(0);
  expect(effortGroup?.querySelectorAll('button[role="radio"]').length).toBe(3);
  await act(async () => root.unmount());
});

it("groups models by provider with a sign-in dot, and says why an enabled provider offers none", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  providersNow = allProviders.map((provider) =>
    provider.instanceId === "grok"
      ? { ...provider, status: "error" as const, auth: { status: "unauthenticated" as const } }
      : provider.instanceId === "cursor"
        ? { ...provider, status: "error" as const }
        : provider,
  );
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () =>
    root.render(<MobileNewBotModel environmentId={envId} model={null} onChange={vi.fn()} />),
  );
  const groups = [...container.querySelectorAll("[aria-label]")]
    .map((el) => el.getAttribute("aria-label") ?? "")
    .filter((label) => /, (Signed in|Not signed in|Unavailable)$/.test(label));
  expect(groups).toContain("Codex, Signed in");
  expect(groups).toContain("Grok, Not signed in");
  expect(groups).toContain("Cursor, Unavailable");
  expect(container.textContent).toContain("Not signed in");
  // A provider that is not ready shows its state and no models to pick.
  const labels = [...container.querySelectorAll('button[role="radio"]')].map((b) => b.textContent ?? "");
  expect(labels.some((text) => text.includes("Grok Code"))).toBe(false);
  expect(labels.some((text) => text.includes("Composer 2"))).toBe(false);
  expect(labels.some((text) => text.includes("Claude Opus 5.5"))).toBe(true);
  providersNow = allProviders;
  await act(async () => root.unmount());
});

it("renders Pi thinking reasoning selector and extra non-reasoning controls symmetrically", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  providersNow = allProviders.map((provider) =>
    provider.instanceId === "pi"
      ? {
          ...provider,
          models: [
            {
              slug: "default",
              name: "Pi settings model",
              isCustom: false,
              isDefault: true,
              capabilities: {
                optionDescriptors: [
                  {
                    type: "select",
                    id: "thinking",
                    label: "Thinking",
                    currentValue: "medium",
                    options: [
                      { id: "off", label: "Off" },
                      { id: "medium", label: "Medium", isDefault: true },
                      { id: "high", label: "High" },
                    ],
                  },
                  {
                    type: "boolean",
                    id: "fastMode",
                    label: "Fast Mode",
                    currentValue: false,
                  },
                ],
              },
            },
          ],
        }
      : provider,
  );
  const onChange = vi.fn();
  const current: ModelSelection = {
    instanceId: ProviderInstanceId.make("pi"),
    model: "default",
    options: [{ id: "thinking", value: "medium" }],
  };
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () =>
    root.render(<MobileNewBotModel environmentId={envId} model={current} onChange={onChange} />),
  );

  const thinkingGroup = container.querySelector('[role="radiogroup"][aria-label="Thinking"]');
  expect(thinkingGroup).not.toBeNull();
  const highBtn = [...(thinkingGroup?.querySelectorAll('button[role="radio"]') ?? [])].find(
    (b) => b.getAttribute("aria-label") === "High",
  ) as HTMLButtonElement | undefined;
  expect(highBtn).toBeDefined();
  await act(async () => {
    highBtn?.click();
  });
  expect(onChange).toHaveBeenCalledWith(
    expect.objectContaining({
      instanceId: "pi",
      model: "default",
      options: expect.arrayContaining([{ id: "thinking", value: "high" }]),
    }),
  );

  const fastSwitch = container.querySelector(
    'button[role="switch"][aria-label="Fast Mode"]',
  ) as HTMLButtonElement | null;
  expect(fastSwitch).not.toBeNull();
  await act(async () => {
    fastSwitch?.click();
  });
  expect(onChange).toHaveBeenCalledWith(
    expect.objectContaining({
      options: expect.arrayContaining([{ id: "fastMode", value: true }]),
    }),
  );

  providersNow = allProviders;
  await act(async () => root.unmount());
});
