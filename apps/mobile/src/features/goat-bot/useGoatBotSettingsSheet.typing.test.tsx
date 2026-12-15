// @vitest-environment jsdom
import { EnvironmentId, ProviderInstanceId } from "@goat2/contracts";
import { act, useRef } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({ present: vi.fn(), clear: vi.fn(), dispatch: vi.fn(), builds: 0 }));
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
      return { isActive: open, isVisible: open, open: () => setOpen(true), onDismissed: () => setOpen(false) };
    },
  };
});
vi.mock("../../state/entities", () => {
  const config = { providers: [], settings: {} };
  return { useEnvironmentServerConfig: () => config };
});
// Counts how often the model list behind the settings sheet is rebuilt.
vi.mock("../../lib/modelOptions", () => ({
  buildModelOptions: () => {
    mocks.builds += 1;
    return [];
  },
  groupByProvider: () => [],
}));

import { useGoatBotSettingsSheet } from "./useGoatBotSettingsSheet";

const selection = { instanceId: ProviderInstanceId.make("codex"), model: "luna" };
// The chat's model menu keeps its identity while the person types, as GoatBotScreen hands it down.
const menu = {
  label: "Luna",
  accessibilityLabel: "Bot model",
  provider: null,
  title: "Bot model",
  items: [],
  opens: true,
  canChange: true,
  saving: false,
  select: vi.fn(),
  selectSelection: vi.fn(),
  selection,
  environmentId: EnvironmentId.make("env"),
};

it("typing into the box neither rebuilds the model list nor replaces the model control's open handler", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  mocks.present.mockClear();
  const opens: Array<(() => void) | undefined> = [];
  const onPromptChange = vi.fn();
  function Probe(props: { readonly prompt: string }) {
    const editorRef = useRef(null);
    const open = useGoatBotSettingsSheet({
      ownerId: "bot",
      menu,
      editorRef,
      prompt: props.prompt,
      onPromptChange,
      runtimeMode: "full-access",
    });
    opens.push(open);
    return <button onClick={open}>Model</button>;
  }
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(() => root.render(<Probe prompt="" />));
    const buildsBefore = mocks.builds;
    for (const prompt of ["안", "안녕", "안녕하", "안녕하세요"]) {
      await act(() => root.render(<Probe prompt={prompt} />));
    }
    expect(mocks.builds - buildsBefore).toBe(0);
    expect(new Set(opens).size).toBe(1);
    // Opening still hands the sheet the words in the box now.
    await act(() => container.querySelector("button")?.click());
    expect(mocks.present.mock.calls.at(-1)?.[0].prompt).toBe("안녕하세요");
    // While the sheet is open, a prompt change made from it is presented again.
    await act(() => root.render(<Probe prompt="안녕하세요!" />));
    expect(mocks.present.mock.calls.at(-1)?.[0].prompt).toBe("안녕하세요!");
  } finally {
    await act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});
