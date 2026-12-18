import { ProviderDriverKind, ProviderInstanceId, type ModelSelection } from "@goat2/contracts";
import { createModelCapabilities } from "@goat2/shared/model";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

import type { ModelOption } from "../lib/modelOptions";

vi.mock("react-native", async () => {
  const { createElement } = await import("react");
  return { View: ({ children }: { children?: ReactNode }) => createElement("div", null, children) };
});
vi.mock("./ui/AppText", async () => { const { createElement } = await import("react"); return { AppText: ({ children }: { children?: ReactNode }) => createElement("span", { "data-text": true }, children) }; });
vi.mock("./ui/AppSymbol", async () => { const { createElement } = await import("react"); return { SymbolView: ({ name }: { name: string }) => createElement("i", { "data-symbol": name }) }; });
vi.mock("./ProviderIcon", () => ({ ProviderIcon: () => null, ProviderInstanceIcon: () => null }));
vi.mock("./ComposerToolbar", async () => {
  const { createElement } = await import("react");
  return { ComposerInlineControl: (props: { label: string; accessibilityLabel: string; suffix?: ReactNode }) =>
    createElement("button", { "aria-label": props.accessibilityLabel }, createElement("b", null, props.label), props.suffix) };
});
import { ComposerModelControl } from "./ComposerModelControl";

const codex = ProviderInstanceId.make("codex");
const astra: ModelOption = {
  key: "codex:gpt-6.3-astra",
  label: "GPT-6.3 Astra",
  shortName: "6.3 Astra",
  subtitle: "",
  providerKey: "codex",
  providerLabel: "Codex",
  providerDriver: "codex",
  isDefault: true,
  isLegacy: false,
  capabilities: createModelCapabilities({
    optionDescriptors: [
      {
        type: "select",
        id: "reasoningEffort",
        label: "Reasoning",
        options: [
          { id: "medium", label: "Medium", isDefault: true },
          { id: "high", label: "High" },
        ],
      },
      { type: "boolean", id: "persistenceMode", label: "Persistence mode" },
      {
        type: "select",
        id: "serviceTier",
        label: "Service Tier",
        options: [
          { id: "default", label: "Standard", isDefault: true },
          { id: "fast", label: "Fast" },
          { id: "ultrafast", label: "Ultrafast" },
        ],
      },
      {
        type: "select",
        id: "cyberAccessProgram",
        label: "Cyber Access",
        options: [
          { id: "standard", label: "Standard", isDefault: true },
          { id: "trusted", label: "Trusted" },
        ],
      },
    ],
  }),
  selection: { instanceId: codex, model: "gpt-6.3-astra" },
};

afterEach(() => vi.unstubAllGlobals());

async function renderControl(options: ModelSelection["options"]) {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(() =>
    root.render(
      <ComposerModelControl
        modelOption={astra}
        selection={{ ...astra.selection, options }}
        provider={ProviderDriverKind.make("codex")}
        prompt=""
        surfaceColor="#000000"
        onPress={() => {}}
      />,
    ),
  );
  const symbols = [...container.querySelectorAll("[data-symbol]")].map((node) => node.getAttribute("data-symbol"));
  const text = container.querySelector("[data-text]")?.textContent ?? "";
  return { container, root, symbols, text };
}

it("shows Persistent as ∞ alone, without the effort word, and Fast as one monochrome bolt", async () => {
  const view = await renderControl([
    { id: "reasoningEffort", value: "high" },
    { id: "serviceTier", value: "fast" },
    { id: "persistenceMode", value: true },
  ]);
  try {
    expect(view.symbols).toEqual(["bolt.fill", "infinity"]);
    expect(view.text).toBe("");
    expect(view.container.textContent).not.toMatch(/Persistent|High|Fast/);
    expect(view.container.querySelector("button")?.getAttribute("aria-label")).toContain("Persistent");
  } finally {
    await act(() => view.root.unmount());
  }
});

it("draws Ultrafast as two bolts beside the effort word", async () => {
  const view = await renderControl([
    { id: "reasoningEffort", value: "high" },
    { id: "serviceTier", value: "ultrafast" },
    { id: "persistenceMode", value: false },
  ]);
  try {
    expect(view.symbols).toEqual(["bolt.fill", "bolt.fill"]);
    expect(view.text).toBe("High");
  } finally {
    await act(() => view.root.unmount());
  }
});

it("shows only the effort word at Standard speed without Persistent", async () => {
  const view = await renderControl([{ id: "reasoningEffort", value: "high" }]);
  try {
    expect(view.symbols).toEqual([]);
    expect(view.text).toBe("High");
  } finally {
    await act(() => view.root.unmount());
  }
});

it("keeps Codex's access program off the chip at Standard and shows it once changed, as on web", async () => {
  const view = await renderControl([
    { id: "reasoningEffort", value: "high" },
    { id: "cyberAccessProgram", value: "trusted" },
  ]);
  try {
    expect(view.text).toBe("High · Trusted");
  } finally {
    await act(() => view.root.unmount());
  }
});
