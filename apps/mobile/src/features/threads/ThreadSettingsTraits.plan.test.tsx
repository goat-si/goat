import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const state = vi.hoisted(() => ({ supported: false as boolean | undefined, mode: "default" as "default" | "plan", select: vi.fn() }));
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
  return { Menu: ({ title, actions, onPressAction, children }: { title: string; actions: { id: string; title: string }[]; onPressAction: (event: { nativeEvent: { event: string } }) => void; children: React.ReactNode }) => createElement("div", null, children, title === "Mode" ? actions.map((action) => createElement("button", { key: action.id, onClick: () => onPressAction({ nativeEvent: { event: action.id } }) }, action.title)) : null) };
});
vi.mock("../../state/server", () => ({ environmentServerConfigsAtom: {} }));
vi.mock("./ChatGptSharingStatus", () => ({ ChatGptSharingStatus: () => null }));
vi.mock("./ReasoningStepSlider", () => ({ ReasoningStepSlider: () => null }));
vi.mock("./thread-settings-session", () => ({ useThreadSettingsSession: () => ({ environmentId: "machine", providerInstanceId: "codex", descriptors: [], promptTraits: {}, appliedModel: null, appliedModelSelection: null, reportedModelSelection: null, runtimeMode: "full-access", runtimeModeChoices: [], interactionMode: state.mode, onUpdateInteractionMode: state.select, onUpdateRuntimeMode: vi.fn() }) }));
import { ThreadSettingsTraits } from "./ThreadSettingsTraits";

it("offers Build and Plan only for the selected host-supported engine", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const container = document.createElement("div");
  const root = createRoot(container);
  state.supported = false;
  await act(() => root.render(<ThreadSettingsTraits onOpenModelPicker={() => {}} />));
  expect(container.textContent).not.toContain("ModeBuild");
  state.supported = undefined;
  state.mode = "plan";
  await act(() => root.render(<ThreadSettingsTraits onOpenModelPicker={() => {}} />));
  expect(container.textContent).toContain("ModePlan");
  expect([...container.querySelectorAll("button")].find((button) => button.textContent === "Plan")).toBeUndefined();
  state.supported = true;
  state.mode = "default";
  await act(() => root.render(<ThreadSettingsTraits onOpenModelPicker={() => {}} />));
  expect(container.textContent).toContain("ModeBuild");
  expect(container.textContent).not.toMatch(/read.?only/i);
  const plan = [...container.querySelectorAll("button")].find((button) => button.textContent === "Plan");
  expect(plan).toBeDefined();
  await act(() => plan!.click());
  expect(state.select).toHaveBeenCalledWith("plan");
  await act(() => root.unmount());
  vi.unstubAllGlobals();
});
