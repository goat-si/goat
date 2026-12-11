// @vitest-environment jsdom
import { EnvironmentId, ProviderInstanceId } from "@goat2/contracts";
import { act, useRef } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({ present: vi.fn(), clear: vi.fn(), dispatch: vi.fn(), configLoaded: true }));
vi.mock("@react-navigation/native", () => ({
  StackActions: { push: (name: string) => ({ type: "PUSH", name }) },
  useNavigation: () => ({ dispatch: mocks.dispatch }),
  useFocusEffect: () => {},
}));
vi.mock("../threads/existing-thread-settings-route", () => ({ useExistingThreadSettingsRoutePresentation: () => ({ present: mocks.present, clear: mocks.clear }) }));
vi.mock("../threads/use-thread-settings-sheet-presentation", async () => {
  const { useState } = await import("react");
  return { useThreadSettingsSheetPresentation: () => {
    const [open, setOpen] = useState(false);
    return { isActive: open, isVisible: open, open: () => setOpen(true), onDismissed: () => setOpen(false) };
  } };
});
vi.mock("../../state/entities", () => { const config = { providers: [], settings: {} }; return { useEnvironmentServerConfig: () => mocks.configLoaded ? config : undefined }; });
vi.mock("../../lib/modelOptions", () => ({ buildModelOptions: () => [], groupByProvider: () => [] }));

import { useGoatBotSettingsSheet } from "./useGoatBotSettingsSheet";

it("presents the shared sheet and writes option changes through the bot", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  mocks.present.mockClear();
  mocks.dispatch.mockClear();
  const save = vi.fn();
  const selection = { instanceId: ProviderInstanceId.make("codex"), model: "luna" };
  function Probe(props: { readonly canChange: boolean; readonly saving: boolean }) {
    const editorRef = useRef(null);
    const open = useGoatBotSettingsSheet({ ownerId: "bot", menu: { label: "Luna", accessibilityLabel: "Bot model", provider: null, title: "Bot model", items: [], opens: props.canChange, canChange: props.canChange, saving: props.saving, select: vi.fn(), selectSelection: save, selection, environmentId: EnvironmentId.make("env") }, editorRef, prompt: "", onPromptChange: vi.fn(), runtimeMode: "full-access" });
    return <button onClick={open}>Model</button>;
  }
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(() => root.render(<Probe canChange saving={false} />));
  await act(() => container.querySelector("button")?.click());
  expect(mocks.dispatch).toHaveBeenCalledWith({ type: "PUSH", name: "ThreadSettingsSheet" });
  const session = mocks.present.mock.calls.at(-1)?.[0];
  expect(session.runtimeMode).toBe("full-access");
  expect(session.onUpdateRuntimeMode).toBeUndefined();
  session.onUpdateOptionSelections([{ id: "reasoningEffort", value: "high" }]);
  expect(save).toHaveBeenCalledWith({ ...selection, options: [{ id: "reasoningEffort", value: "high" }] });
  mocks.clear.mockClear();
  await act(() => root.render(<Probe canChange={false} saving />));
  expect(mocks.clear).not.toHaveBeenCalled();
  await act(() => root.render(<Probe canChange={false} saving={false} />));
  expect(mocks.clear).toHaveBeenCalledWith("bot");
  await act(() => root.unmount());
  vi.unstubAllGlobals();
});

it("opens without a chat runtime and still saves model and effort", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  mocks.present.mockClear();
  mocks.dispatch.mockClear();
  const save = vi.fn();
  const selection = { instanceId: ProviderInstanceId.make("codex"), model: "luna" };
  function Probe() {
    const editorRef = useRef(null);
    const open = useGoatBotSettingsSheet({ ownerId: "bot", menu: { label: "Luna", accessibilityLabel: "Bot model", provider: null, title: "Bot model", items: [], opens: true, canChange: true, select: vi.fn(), selectSelection: save, selection, environmentId: EnvironmentId.make("env") }, editorRef, prompt: "", onPromptChange: vi.fn(), runtimeMode: null });
    return <button onClick={open}>Model</button>;
  }
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(() => root.render(<Probe />));
  await act(() => container.querySelector("button")?.click());
  expect(mocks.dispatch).toHaveBeenCalledWith({ type: "PUSH", name: "ThreadSettingsSheet" });
  const session = mocks.present.mock.calls.at(-1)?.[0];
  expect(session.runtimeMode).toBeNull();
  session.onUpdateOptionSelections([{ id: "reasoningEffort", value: "high" }]);
  expect(save).toHaveBeenCalledWith({ ...selection, options: [{ id: "reasoningEffort", value: "high" }] });
  session.onSelectModel({ selection: { ...selection, model: "astra" } });
  expect(save).toHaveBeenLastCalledWith({ ...selection, model: "astra" });
  await act(() => root.unmount());
  vi.unstubAllGlobals();
});

it("becomes available when the bot's server config loads", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  mocks.configLoaded = false;
  mocks.dispatch.mockClear();
  const selection = { instanceId: ProviderInstanceId.make("codex"), model: "luna" };
  function Probe() {
    const editorRef = useRef(null);
    const open = useGoatBotSettingsSheet({ ownerId: "bot", menu: { label: "Luna", accessibilityLabel: "Bot model", provider: null, title: "Bot model", items: [], opens: true, canChange: true, select: vi.fn(), selectSelection: vi.fn(), selection, environmentId: EnvironmentId.make("env") }, editorRef, prompt: "", onPromptChange: vi.fn(), runtimeMode: null });
    return <button disabled={!open} onClick={open}>Model</button>;
  }
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(() => root.render(<Probe />));
  expect(container.querySelector("button")?.disabled).toBe(true);
  mocks.configLoaded = true;
  await act(() => root.render(<Probe />));
  expect(container.querySelector("button")?.disabled).toBe(false);
  await act(() => container.querySelector("button")?.click());
  expect(mocks.dispatch).toHaveBeenCalledWith({ type: "PUSH", name: "ThreadSettingsSheet" });
  await act(() => root.unmount());
  vi.unstubAllGlobals();
});
