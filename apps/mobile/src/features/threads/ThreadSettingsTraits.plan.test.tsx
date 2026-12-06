import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

const state = vi.hoisted(() => ({ supported: false as boolean | undefined, mode: "default" as "default" | "plan", select: vi.fn(), planOn: false, runtimeWritable: true }));
vi.mock("@goat/client-runtime/goat2/plan-mode-switch", () => ({
  get GOAT2_PLAN_MODE_ENABLED() {
    return state.planOn;
  },
}));
vi.mock("@effect/atom-react", () => ({ useAtomValue: () => new Map([["machine", { providers: [{ instanceId: "codex", showInteractionModeToggle: state.supported }] }]]) }));
vi.mock("react-native", async () => {
  const { createElement } = await import("react");
  return { View: ({ children }: { children?: React.ReactNode }) => createElement("div", null, children), Pressable: ({ children }: { children?: React.ReactNode }) => createElement("div", null, children) };
});
vi.mock("../../components/ui/AppText", async () => { const { createElement } = await import("react"); return { AppText: ({ children }: { children?: React.ReactNode }) => createElement("span", null, children) }; });
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/Dialog", () => ({ alert: vi.fn() }));
vi.mock("../../components/ui/ThemedSwitch", () => ({ ThemedSwitch: () => null }));
vi.mock("../../components/ui/Menu", async () => {
  const { createElement } = await import("react");
  return { Menu: ({ title, actions, onPressAction, children }: { title: string; actions: { id: string; title: string }[]; onPressAction: (event: { nativeEvent: { event: string } }) => void; children: React.ReactNode }) => createElement("div", { "data-menu": title }, children, title === "Mode" ? actions.map((action) => createElement("button", { key: action.id, onClick: () => onPressAction({ nativeEvent: { event: action.id } }) }, action.title)) : null) };
});
vi.mock("../../state/server", () => ({ environmentServerConfigsAtom: {} }));
vi.mock("./ChatGptSharingStatus", () => ({ ChatGptSharingStatus: () => null }));
vi.mock("./ReasoningStepSlider", () => ({ ReasoningStepSlider: () => null }));
vi.mock("./thread-settings-session", () => ({ useThreadSettingsSession: () => ({ environmentId: "machine", providerInstanceId: "codex", descriptors: [], promptTraits: {}, appliedModel: null, appliedModelSelection: null, reportedModelSelection: null, runtimeMode: "full-access", runtimeModeChoices: [], interactionMode: state.mode, onUpdateInteractionMode: state.select, onUpdateRuntimeMode: state.runtimeWritable ? vi.fn() : undefined }) }));
import { ThreadSettingsTraits } from "./ThreadSettingsTraits";

afterEach(() => {
  state.planOn = false;
  state.runtimeWritable = true;
  state.select.mockReset();
  vi.unstubAllGlobals();
});

async function render() {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(() => root.render(<ThreadSettingsTraits onOpenModelPicker={() => {}} />));
  return { container, root };
}

it("shows runtime without a menu when it is read-only", async () => {
  state.runtimeWritable = false;
  const view = await render();
  expect(view.container.textContent).toContain("Runtime");
  expect(view.container.querySelector('[data-menu="Runtime"]')).toBeNull();
  await act(() => view.root.unmount());
});

// Owner 2026-12-05: Plan mode is off. The thread settings sheet shows no Mode row, for any provider or thread.
it("shows no Mode row while Plan mode is off, even for a supported engine or a thread saved in Plan", async () => {
  for (const [supported, mode] of [[true, "default"], [true, "plan"], [undefined, "plan"]] as const) {
    state.supported = supported;
    state.mode = mode;
    const { container, root } = await render();
    expect(container.textContent).not.toContain("Mode");
    expect(container.querySelectorAll("button")).toHaveLength(0);
    await act(() => root.unmount());
  }
});

it("offers Build and Plan, with Plan mode on, only for the selected host-supported engine", async () => {
  state.planOn = true;
  state.supported = false;
  state.mode = "default";
  let view = await render();
  expect(view.container.textContent).not.toContain("ModeBuild");
  await act(() => view.root.unmount());

  state.supported = undefined;
  state.mode = "plan";
  view = await render();
  expect(view.container.textContent).toContain("ModePlan");
  expect([...view.container.querySelectorAll("button")].find((button) => button.textContent === "Plan")).toBeUndefined();
  await act(() => view.root.unmount());

  state.supported = true;
  state.mode = "default";
  view = await render();
  expect(view.container.textContent).toContain("ModeBuild");
  expect(view.container.textContent).not.toMatch(/read.?only/i);
  const plan = [...view.container.querySelectorAll("button")].find((button) => button.textContent === "Plan");
  expect(plan).toBeDefined();
  await act(() => plan!.click());
  expect(state.select).toHaveBeenCalledWith("plan");
  await act(() => view.root.unmount());
});
