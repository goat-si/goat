// @vitest-environment jsdom
import { EnvironmentId, ProviderInstanceId } from "@goat2/contracts";
import { act, useRef } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  present: vi.fn(),
  clear: vi.fn(),
  dispatch: vi.fn(),
  builds: 0,
  config: { providers: [], settings: {} } as object,
  dismiss: null as null | (() => void),
}));
vi.mock("@react-navigation/native", () => ({
  StackActions: { push: (name: string) => ({ type: "PUSH", name }) },
  useNavigation: () => ({ dispatch: mocks.dispatch }),
  useFocusEffect: () => {},
}));
vi.mock("../threads/existing-thread-settings-route", () => ({
  useExistingThreadSettingsRoutePresentation: () => ({ present: mocks.present, clear: mocks.clear }),
}));
vi.mock("../threads/use-thread-settings-sheet-presentation", async () => {
  const { useState } = await import("react");
  return {
    useThreadSettingsSheetPresentation: () => {
      const [open, setOpen] = useState(false);
      mocks.dismiss = () => setOpen(false);
      return { isActive: open, isVisible: open, open: () => setOpen(true), onDismissed: () => setOpen(false) };
    },
  };
});
vi.mock("../../state/entities", () => ({ useEnvironmentServerConfig: () => mocks.config }));
// Counts how often the model list behind the settings sheet is built, and names each build so a
// presented session shows which config it came from.
vi.mock("../../lib/modelOptions", () => ({
  buildModelOptions: (config: object) => {
    mocks.builds += 1;
    return [{ build: mocks.builds, config, selection: { instanceId: "none", model: "none" } }];
  },
  groupByProvider: (options: unknown) => options,
}));

import { useGoatBotSettingsSheet } from "./useGoatBotSettingsSheet";

const selection = { instanceId: ProviderInstanceId.make("codex"), model: "luna" };
// The chat's model menu keeps its identity while the person types, as GoatBotScreen hands it down.
function makeMenu(state: { readonly canChange: boolean; readonly saving: boolean }) {
  return {
    label: "Luna",
    accessibilityLabel: "Bot model",
    provider: null,
    title: "Bot model",
    items: [],
    opens: state.canChange,
    canChange: state.canChange,
    saving: state.saving,
    select: vi.fn(),
    selectSelection: vi.fn(),
    selection,
    environmentId: EnvironmentId.make("env"),
  };
}
const editable = makeMenu({ canChange: true, saving: false });
const readOnly = makeMenu({ canChange: false, saving: false });
const savingElsewhere = makeMenu({ canChange: false, saving: true });

type Menu = ReturnType<typeof makeMenu> | null;
const opens: Array<(() => void) | undefined> = [];
const onPromptChange = vi.fn();
function Probe(props: { readonly prompt: string; readonly menu: Menu }) {
  const editorRef = useRef(null);
  const open = useGoatBotSettingsSheet({
    ownerId: "bot",
    menu: props.menu,
    editorRef,
    prompt: props.prompt,
    onPromptChange,
    runtimeMode: "full-access",
  });
  opens.push(open);
  return <button onClick={open}>Model</button>;
}

let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
const show = (prompt: string, menu: Menu) => act(() => root.render(<Probe prompt={prompt} menu={menu} />));
const presented = () => mocks.present.mock.calls.at(-1)?.[0];

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  mocks.present.mockClear();
  mocks.dispatch.mockClear();
  mocks.builds = 0;
  mocks.config = { providers: [], settings: {} };
  opens.length = 0;
  container = document.createElement("div");
  root = createRoot(container);
});

afterEach(async () => {
  await act(() => root.unmount());
  vi.unstubAllGlobals();
});

it("builds no model list for a bot whose model cannot change, nor for a closed sheet while the person types", async () => {
  for (const prompt of ["", "안", "안녕", "안녕하세요"]) await show(prompt, readOnly);
  expect(opens.at(-1)).toBeUndefined();
  expect(mocks.builds).toBe(0);
  for (const prompt of ["안녕하세요", "안녕하세요 ", "안녕하세요 고"]) await show(prompt, editable);
  expect(opens.at(-1)).toBeTypeOf("function");
  // Typing keeps one open handler, so the model control keeps its props.
  expect(new Set(opens.slice(4)).size).toBe(1);
  expect(mocks.builds).toBe(0);
  expect(mocks.present).not.toHaveBeenCalled();
});

it("builds the list on the first press, reuses it while the same config and model show, and an open sheet gets the latest words and config", async () => {
  await show("", editable);
  await show("안녕", editable);
  await act(() => container.querySelector("button")?.click());
  expect(mocks.builds).toBe(1);
  expect(mocks.dispatch).toHaveBeenCalledWith({ type: "PUSH", name: "ThreadSettingsSheet" });
  expect(presented().prompt).toBe("안녕");
  // A prompt edit made while the sheet is open is presented again with the same list.
  await show("안녕하세요", editable);
  expect(presented().prompt).toBe("안녕하세요");
  expect(mocks.builds).toBe(1);
  // New server config while open: the sheet shows the list built from it.
  const next = { providers: [], settings: {} };
  mocks.config = next;
  await show("안녕하세요", editable);
  expect(mocks.builds).toBe(2);
  expect(presented().providerGroups[0].config).toBe(next);
  // Closed and opened again with the same config and model: the list is reused.
  await act(() => mocks.dismiss?.());
  await show("안녕하세요!", editable);
  await act(() => container.querySelector("button")?.click());
  expect(mocks.builds).toBe(2);
  expect(presented().prompt).toBe("안녕하세요!");
  // Settings edits still write through the bot.
  presented().onUpdateOptionSelections([{ id: "reasoningEffort", value: "high" }]);
  expect(editable.selectSelection).toHaveBeenCalledWith({ ...selection, options: [{ id: "reasoningEffort", value: "high" }] });
});

it("a held open handler presents nothing once the chat shows a bot whose model it cannot change", async () => {
  for (const menu of [readOnly, savingElsewhere, null]) {
    mocks.present.mockClear();
    mocks.dispatch.mockClear();
    await show("draft", editable);
    const held = opens.at(-1);
    expect(held).toBeTypeOf("function");
    await show("draft", menu);
    expect(opens.at(-1)).toBeUndefined();
    await act(() => held?.());
    expect(mocks.present).not.toHaveBeenCalled();
    expect(mocks.dispatch).not.toHaveBeenCalled();
  }
  expect(mocks.builds).toBe(0);
});

it("ignores a delayed tap from a draft pane that was replaced", async () => {
  await show("first draft", editable);
  const previous = opens.at(-1);
  expect(previous).toBeTypeOf("function");
  // The composer keys the pane by its draft address, even for two chats with the same bot.
  await act(() => root.render(<Probe key="second-chat" prompt="새 초안" menu={editable} />));
  await act(() => previous?.());
  expect(mocks.present).not.toHaveBeenCalled();
  expect(mocks.builds).toBe(0);
  await act(() => container.querySelector("button")?.click());
  expect(presented().prompt).toBe("새 초안");
  expect(mocks.builds).toBe(1);
});

it("through a secondary, builds the list from the Hub's providers the menu carries instead of this host's", async () => {
  const hub = { providers: [], settings: { providerInstances: {} } };
  const viaHub = { ...editable, serverConfig: hub };
  await show("", viaHub as Menu);
  await act(() => container.querySelector("button")?.click());
  expect(mocks.builds).toBe(1);
  expect(presented().providerGroups[0].config).toBe(hub);
  expect(presented().providerGroups[0].config).not.toBe(mocks.config);
});
