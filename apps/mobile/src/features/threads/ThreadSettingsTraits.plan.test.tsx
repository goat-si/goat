import type { ProviderOptionDescriptor } from "@goat2/contracts";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

type MenuAction = { id: string; title: string; state?: string; subactions?: MenuAction[] };

const persistence = vi.hoisted(() => ({
  visible: false, disabled: false, enabled: false, toggle: vi.fn(),
}));
const state = vi.hoisted(() => ({
  supported: false as boolean | undefined,
  mode: "default" as "default" | "plan",
  select: vi.fn(),
  planOn: false,
  runtimeWritable: true,
  descriptors: [] as ProviderOptionDescriptor[],
  hasModel: true,
  applyOptionChange: vi.fn(),
  applyOptionChanges: vi.fn(),
  updateRuntime: vi.fn(),
  slider: null as null | { steps: { label: string }[]; index: number; dimmed?: boolean; onCommit: (index: number) => void },
}));
vi.mock("@goat2/client/plan-mode-switch", () => ({
  get GOAT2_PLAN_MODE_ENABLED() {
    return state.planOn;
  },
}));
vi.mock("@effect/atom-react", () => ({ useAtomValue: () => new Map([["machine", { providers: [{ instanceId: "local", showInteractionModeToggle: state.supported }] }]]) }));
vi.mock("react-native", async () => {
  const { createElement } = await import("react");
  return {
    StyleSheet: { hairlineWidth: 0.5 },
    View: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
    Pressable: (props: {
      children?: ReactNode;
      accessibilityRole?: string;
      accessibilityLabel?: string;
      accessibilityState?: { checked?: boolean };
      disabled?: boolean;
      onPress?: () => void;
    }) => createElement("button", {
      role: props.accessibilityRole, "aria-label": props.accessibilityLabel,
      "aria-checked": props.accessibilityState?.checked, disabled: props.disabled, onClick: props.onPress,
    }, props.children),
  };
});
vi.mock("../../components/ui/AppText", async () => { const { createElement } = await import("react"); return { AppText: ({ children, accessibilityRole }: { children?: ReactNode; accessibilityRole?: string }) => createElement("span", { role: accessibilityRole }, children) }; });
vi.mock("../../components/ui/AppSymbol", async () => { const { createElement } = await import("react"); return { SymbolView: ({ name }: { name: string }) => createElement("i", { "data-symbol": name }) }; });
vi.mock("../../components/ProviderIcon", () => ({ ProviderIcon: () => null }));
vi.mock("../../components/ui/Dialog", () => ({ alert: vi.fn() }));
vi.mock("../../components/ui/Menu", async () => {
  const { createElement } = await import("react");
  const leaves = (actions: MenuAction[]): MenuAction[] => actions.flatMap((action) => action.subactions ? leaves(action.subactions) : [action]);
  return { Menu: ({ title, actions, onPressAction, children }: { title: string; actions: MenuAction[]; onPressAction: (event: { nativeEvent: { event: string } }) => void; children: ReactNode }) => createElement("div", { "data-menu": title }, children, leaves(actions).map((action) => createElement("button", { key: action.id, "data-action": action.id, "data-state": action.state, onClick: () => onPressAction({ nativeEvent: { event: action.id } }) }, action.title))) };
});
vi.mock("../../state/server", () => ({ environmentServerConfigsAtom: {} }));
vi.mock("./ChatGptSharingStatus", () => ({ ChatGptSharingStatus: () => null }));
vi.mock("./ReasoningStepSlider", async () => {
  const { createElement } = await import("react");
  return { ReasoningStepSlider: (props: NonNullable<typeof state.slider>) => {
    state.slider = props;
    return createElement("div", { "data-slider": props.steps.map((step) => step.label).join("|"), "data-dimmed": String(props.dimmed === true) });
  } };
});
vi.mock("./thread-settings-session", () => ({ useThreadSettingsSession: () => ({
  persistence: persistence.visible ? { ...persistence } : undefined,
  environmentId: "machine", providerInstanceId: "local", descriptors: state.descriptors,
  promptTraits: { primarySelectDescriptor: state.descriptors.find((descriptor) => descriptor.type === "select") ?? null, ultrathinkPromptControlled: false, ultrathinkInBodyText: false },
  appliedModel: state.hasModel ? { label: "GPT-6.3 Astra", shortName: "6.3 Astra", subtitle: "", providerDriver: "codex", capabilities: {} } : null,
  appliedModelSelection: state.hasModel ? { instanceId: "local", model: "gpt-6.3-astra" } : null,
  reportedModelSelection: null, runtimeMode: "full-access",
  runtimeModeChoices: [{ mode: "full-access", label: "Full access", description: "Runs without asking" }, { mode: "approval-required", label: "Ask first" }],
  interactionMode: state.mode, onUpdateInteractionMode: state.select,
  onUpdateRuntimeMode: state.runtimeWritable ? state.updateRuntime : undefined,
  applyOptionChange: state.applyOptionChange, applyOptionChanges: state.applyOptionChanges,
}) }));
import { ThreadSettingsTraits } from "./ThreadSettingsTraits";

const astraEffort: ProviderOptionDescriptor = {
  type: "select", id: "reasoningEffort", label: "Reasoning", currentValue: "high",
  options: [{ id: "low", label: "Low" }, { id: "medium", label: "Medium", isDefault: true }, { id: "high", label: "High" }, { id: "xhigh", label: "Extra High" }],
};
const serviceTier: ProviderOptionDescriptor = {
  type: "select", id: "serviceTier", label: "Service Tier", currentValue: "default",
  options: [{ id: "default", label: "Standard", isDefault: true }, { id: "fast", label: "Fast" }, { id: "ultrafast", label: "Ultrafast" }],
};
const claude: ProviderOptionDescriptor[] = [
  { type: "select", id: "effort", label: "Effort", currentValue: "high", options: [{ id: "high", label: "High", isDefault: true }, { id: "xhigh", label: "Extra High" }, { id: "max", label: "Max" }] },
  { type: "boolean", id: "ultracode", label: "Ultracode", currentValue: false },
  { type: "boolean", id: "fastMode", label: "Fast Mode", currentValue: false },
  { type: "select", id: "contextWindow", label: "Context window", currentValue: "1m", options: [{ id: "200k", label: "200K" }, { id: "1m", label: "1M" }] },
];

afterEach(() => {
  Object.assign(persistence, { visible: false, disabled: false, enabled: false });
  persistence.toggle.mockReset();
  Object.assign(state, { planOn: false, runtimeWritable: true, descriptors: [], hasModel: true, slider: null });
  for (const fn of [state.select, state.applyOptionChange, state.applyOptionChanges, state.updateRuntime]) fn.mockReset();
  vi.unstubAllGlobals();
});

async function render() {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const container = document.createElement("div");
  const root = createRoot(container);
  const onOpenModelPicker = vi.fn();
  await act(() => root.render(<ThreadSettingsTraits onOpenModelPicker={onOpenModelPicker} />));
  const menus = (title: string) => [...container.querySelectorAll('[data-menu="' + title + '"]')];
  const action = (id: string) => container.querySelector<HTMLButtonElement>('[data-action="' + id + '"]');
  return { container, root, onOpenModelPicker, menus, action };
}

it("splits GPT-6.3 Astra Persistent onto the ∞ switch beside the slider and leaves it from any step", async () => {
  state.descriptors = [astraEffort, serviceTier];
  Object.assign(persistence, { visible: true, enabled: true });
  const view = await render();
  try {
    expect(view.container.querySelector("[role=header]")?.textContent).toBe("Persistent");
    expect(state.slider?.steps.map((step) => step.label)).toEqual(["Low", "Medium", "High", "Extra High"]);
    expect(state.slider?.dimmed).toBe(true);
    const infinity = view.container.querySelector<HTMLButtonElement>('[role="switch"]');
    expect(infinity?.getAttribute("aria-label")).toBe("Persistence mode");
    expect(infinity?.getAttribute("aria-checked")).toBe("true");
    expect(infinity?.querySelector('[data-symbol="infinity"]')).not.toBeNull();
    await act(() => state.slider?.onCommit(1));
    expect(state.applyOptionChanges).toHaveBeenCalledWith([{ id: "reasoningEffort", value: "medium" }], { leavePersistence: true });
    await act(() => infinity?.click());
    expect(persistence.toggle).toHaveBeenCalledOnce();
  } finally {
    await act(() => view.root.unmount());
  }
});

it("honors the persistence lock and omits the ∞ switch for models without it", async () => {
  state.descriptors = [astraEffort];
  const view = await render();
  expect(view.container.querySelector('[role="switch"]')).toBeNull();
  expect(view.container.querySelector("[role=header]")?.textContent).toBe("High");
  Object.assign(persistence, { visible: true, disabled: true, enabled: false });
  await act(() => view.root.render(<ThreadSettingsTraits onOpenModelPicker={() => {}} />));
  await act(() => view.container.querySelector<HTMLButtonElement>('[role="switch"]')?.click());
  expect(persistence.toggle).not.toHaveBeenCalled();
  await act(() => view.root.unmount());
});

it("folds Claude Ultracode in as the last slider step and runs it at Extra High", async () => {
  state.descriptors = claude;
  const view = await render();
  try {
    expect(state.slider?.steps.map((step) => step.label)).toEqual(["High", "Extra High", "Max", "Ultracode"]);
    await act(() => state.slider?.onCommit(3));
    expect(state.applyOptionChanges).toHaveBeenCalledWith(
      [{ id: "effort", value: "xhigh" }, { id: "ultracode", value: true }],
      { leavePersistence: false },
    );
    expect(view.container.textContent).not.toContain("Ultracode" + "Off");
    expect(view.action("bool:ultracode")).toBeNull();
  } finally {
    await act(() => view.root.unmount());
  }
});

it("offers Speed from the top-left corner and the footer, options and Runtime from the footer", async () => {
  state.descriptors = claude;
  const view = await render();
  try {
    expect(view.menus("Speed")).toHaveLength(2);
    expect(view.menus("Options")).toHaveLength(2);
    expect(view.menus("Runtime")).toHaveLength(1);
    expect(view.container.textContent).toContain("1M");
    expect(view.container.textContent).toContain("Full access");
    const fast = view.menus("Speed")[1]?.querySelector<HTMLButtonElement>('[data-action="speed:fast"]');
    await act(() => fast?.click());
    expect(state.applyOptionChange).toHaveBeenCalledWith("fastMode", true);
    const runtime = view.menus("Runtime")[0]?.querySelector<HTMLButtonElement>('[data-action="runtime:approval-required"]');
    await act(() => runtime?.click());
    expect(state.updateRuntime).toHaveBeenCalledWith("approval-required");
    await act(() => view.onOpenModelPicker.mockReset());
    await act(() => view.container.querySelector<HTMLButtonElement>('[aria-label="Change model, current GPT-6.3 Astra"]')?.click());
    expect(view.onOpenModelPicker).toHaveBeenCalledOnce();
  } finally {
    await act(() => view.root.unmount());
  }
});

it("keeps a non-reasoning model's silhouette: Standard title, an Off track and no Speed corner", async () => {
  state.descriptors = [];
  const view = await render();
  try {
    expect(view.container.querySelector("[role=header]")?.textContent).toBe("Standard");
    expect(view.container.querySelector("[data-slider]")?.getAttribute("data-slider")).toBe("");
    expect(view.menus("Speed")).toHaveLength(0);
    expect(view.container.textContent).toContain("has no reasoning levels to choose from.");
    expect(view.menus("Runtime")).toHaveLength(1);
  } finally {
    await act(() => view.root.unmount());
  }
});

it("shows runtime without a menu when it is read-only", async () => {
  state.runtimeWritable = false;
  const view = await render();
  expect(view.container.querySelector('[aria-label="Runtime, Full access"]')).not.toBeNull();
  expect(view.menus("Runtime")).toHaveLength(0);
  expect(view.action("runtime:full-access")).toBeNull();
  await act(() => view.root.unmount());
});

// Owner 2026-12-05: Plan mode is off. The thread settings sheet shows no Mode choice, for any provider or thread.
it("shows no Mode choice while Plan mode is off, even for a supported engine or a thread saved in Plan", async () => {
  for (const [supported, mode] of [[true, "default"], [true, "plan"], [undefined, "plan"]] as const) {
    state.supported = supported;
    state.mode = mode;
    const view = await render();
    expect(view.container.textContent).not.toContain("Mode");
    expect(view.action("mode:plan")).toBeNull();
    await act(() => view.root.unmount());
  }
});

it("offers Build and Plan in the options menu, with Plan mode on, only for the selected host-supported engine", async () => {
  state.planOn = true;
  state.supported = false;
  state.mode = "default";
  let view = await render();
  expect(view.action("mode:plan")).toBeNull();
  await act(() => view.root.unmount());

  state.supported = undefined;
  state.mode = "plan";
  view = await render();
  expect(view.action("mode:plan")).toBeNull();
  expect(view.action("mode")?.textContent).toBe("Mode");
  await act(() => view.root.unmount());

  state.supported = true;
  state.mode = "default";
  view = await render();
  expect(view.action("mode:default")?.getAttribute("data-state")).toBe("on");
  await act(() => view.action("mode:plan")?.click());
  expect(state.select).toHaveBeenCalledWith("plan");
  await act(() => view.root.unmount());
});

