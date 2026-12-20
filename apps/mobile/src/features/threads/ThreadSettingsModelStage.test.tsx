import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

import type { ModelOption, ProviderGroup } from "../../lib/modelOptions";
import type { ThreadSettingsSessionValue } from "./thread-settings-session";

const ui = vi.hoisted(() => ({
  keyboard: 0,
  platform: "ios" as "ios" | "android",
  dockProps: null as Record<string, unknown> | null,
  listProps: null as Record<string, unknown> | null,
  listMounts: 0,
  scrollToOffset: vi.fn(),
  scrollToIndex: vi.fn(),
}));
vi.mock("react-native", async () => {
  const { createElement } = await import("react");
  type Props = { children?: ReactNode; accessibilityRole?: string; accessibilityLabel?: string; accessibilityState?: { selected?: boolean; checked?: boolean }; onPress?: () => void; disabled?: boolean } & Record<string, unknown>;
  return {
    Platform: {
      get OS() {
        return ui.platform;
      },
    },
    StyleSheet: { hairlineWidth: 0.5 },
    View: ({ children }: Props) => createElement("div", null, children),
    ScrollView: ({ children, ...rest }: Props) => {
      ui.dockProps = rest;
      return createElement("div", { "data-dock": true }, children);
    },
    RefreshControl: () => null,
    Pressable: (props: Props) => createElement("button", {
      role: props.accessibilityRole, "aria-label": props.accessibilityLabel,
      "aria-selected": props.accessibilityState?.selected, "aria-checked": props.accessibilityState?.checked,
      disabled: props.disabled, onClick: props.onPress,
    }, props.children),
    TextInput: (props: { placeholder: string; value: string; onChangeText: (text: string) => void }) =>
      createElement("input", { placeholder: props.placeholder, value: props.value, onChange: (event: { target: { value: string } }) => props.onChangeText(event.target.value) }),
  };
});
vi.mock("@legendapp/list/react-native", async () => {
  const { createElement, useEffect, useImperativeHandle } = await import("react");
  return {
    LegendList: (props: {
      ref?: React.Ref<{ scrollToOffset: typeof ui.scrollToOffset; scrollToIndex: typeof ui.scrollToIndex }>;
      data: ModelOption[];
      renderItem: (info: { item: ModelOption }) => ReactNode;
      ListHeaderComponent?: ReactNode;
      ListEmptyComponent?: ReactNode;
      ListFooterComponent?: ReactNode;
    } & Record<string, unknown>) => {
      ui.listProps = props;
      useImperativeHandle(props.ref, () => ({
        scrollToOffset: ui.scrollToOffset,
        scrollToIndex: ui.scrollToIndex,
      }));
      useEffect(() => {
        ui.listMounts += 1;
      }, []);
      return createElement("div", { "data-list": true }, props.ListHeaderComponent, props.data.length === 0 ? props.ListEmptyComponent : props.data.map((item) => createElement("div", { key: item.key }, props.renderItem({ item }))), props.ListFooterComponent);
    },
  };
});
vi.mock("react-native-keyboard-controller", () => ({
  useKeyboardState: (select: (state: { isVisible: boolean; height: number }) => number) => select({ isVisible: ui.keyboard > 0, height: ui.keyboard }),
}));
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ bottom: 34, top: 0, left: 0, right: 0 }) }));
vi.mock("../../components/ui/AppText", async () => { const { createElement } = await import("react"); return { AppText: ({ children, accessibilityRole }: { children?: ReactNode; accessibilityRole?: string }) => createElement("span", { role: accessibilityRole }, children) }; });
vi.mock("../../components/ui/AppSymbol", async () => { const { createElement } = await import("react"); return { SymbolView: ({ name }: { name: string }) => createElement("i", { "data-symbol": name }) }; });
vi.mock("../../components/ProviderIcon", () => ({ ProviderIcon: () => null }));
vi.mock("../../components/ui/Menu", async () => { const { createElement } = await import("react"); return { Menu: ({ title, children }: { title: string; children: ReactNode }) => createElement("div", { "data-menu": title }, children) }; });
vi.mock("./ThreadSettingsCatalog", () => ({ useThreadSettingsCatalogRefresh: () => ({ isRefreshingProviders: false, refreshProviders: vi.fn() }) }));
const session = vi.hoisted(() => ({ current: null as unknown }));
vi.mock("./ThreadSettingsControls", async () => {
  const { createElement } = await import("react");
  return {
    useThreadSettingsControls: () => ({ session: session.current, modelLabel: "6.3 Astra" }),
    effortTitle: () => "High",
    EffortSliderRow: () => createElement("div", { "data-deck-slider": true }),
    ThreadSettingsFooter: () => createElement("div", { "data-footer": true }),
  };
});
import {
  FAVORITES_TAB,
  ThreadSettingsModelStage,
  activeProviderTab,
  providerTabModels,
} from "./ThreadSettingsModelStage";

function model(providerKey: string, providerLabel: string, id: string, label: string, extra: Partial<ModelOption> = {}): ModelOption {
  return {
    key: providerKey + ":" + id, label, subtitle: "", providerKey, providerLabel, providerDriver: providerKey,
    isDefault: false, isLegacy: false, capabilities: null,
    selection: { instanceId: providerKey, model: id } as ModelOption["selection"],
    ...extra,
  };
}
const astra = model("codex", "Codex", "gpt-6.3-astra", "GPT-6.3 Astra", { isDefault: true });
const terra = model("codex", "Codex", "gpt-6.1-terra", "GPT-6.1 Terra");
const opus = model("claudeAgent", "Claude", "claude-opus-5-5", "Claude Opus 5.5");
const haiku = model("claudeAgent", "Claude", "claude-haiku-5-5", "Claude Haiku 5.5");
const groups: ProviderGroup[] = [
  { providerKey: "claudeAgent", providerLabel: "Claude", models: [opus, haiku] },
  { providerKey: "codex", providerLabel: "Codex", models: [astra, terra] },
];

function fakeSession(overrides: Partial<ThreadSettingsSessionValue> = {}): ThreadSettingsSessionValue {
  const value = {
    environmentId: "env", providerGroups: groups, appliedModel: astra, favoriteKeys: new Set([opus.key]),
    favoritesLoaded: true, favoritesOnly: false, providerFilter: null, searchQuery: "", showLegacy: false,
    manageHidden: false, hasLegacyModels: false, pendingHiddenKeys: new Set<string>(),
    isApplied: (option: ModelOption) => option.key === astra.key,
    selectModel: vi.fn(() => true), toggleFavorite: vi.fn(), toggleHidden: vi.fn(),
    setSearchQuery: vi.fn(), setFavoritesOnly: vi.fn(), setProviderFilter: vi.fn(),
    setShowLegacy: vi.fn(), setManageHidden: vi.fn(),
    ...overrides,
  };
  return value as unknown as ThreadSettingsSessionValue;
}

afterEach(() => {
  ui.keyboard = 0;
  ui.platform = "ios";
  ui.dockProps = null;
  ui.listProps = null;
  ui.listMounts = 0;
  ui.scrollToOffset.mockClear();
  ui.scrollToIndex.mockClear();
  vi.unstubAllGlobals();
});

describe("provider dock tabs", () => {
  it("opens on the provider of the model in use", () => {
    expect(activeProviderTab(fakeSession())).toBe("codex");
    expect(activeProviderTab(fakeSession({ providerFilter: "claudeAgent" }))).toBe("claudeAgent");
    expect(activeProviderTab(fakeSession({ favoritesOnly: true }))).toBe(FAVORITES_TAB);
  });

  it("lists one provider per tab and searches inside it", () => {
    const codex = fakeSession();
    expect(providerTabModels(codex, "codex").models.map((option) => option.label)).toEqual(["GPT-6.3 Astra", "GPT-6.1 Terra"]);
    expect(providerTabModels(fakeSession({ searchQuery: "opus" }), "codex").models).toEqual([]);
  });

  it("lists favorites, and searches every provider from the favorites tab", () => {
    expect(providerTabModels(fakeSession(), FAVORITES_TAB).models.map((option) => option.label)).toEqual(["Claude Opus 5.5"]);
    expect(providerTabModels(fakeSession({ searchQuery: "5.5" }), FAVORITES_TAB).models.map((option) => option.label)).toEqual(["Claude Opus 5.5", "Claude Haiku 5.5"]);
  });
});

async function render(value: ThreadSettingsSessionValue) {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  session.current = value;
  const container = document.createElement("div");
  const root = createRoot(container);
  const onCollapse = vi.fn();
  const onClose = vi.fn();
  await act(() => root.render(<ThreadSettingsModelStage height={675} onCollapse={onCollapse} onClose={onClose} />));
  return { container, root, onCollapse, onClose };
}

it("expands into a dock, an in-card search and rows without checkmarks, with the deck pinned below", async () => {
  const value = fakeSession();
  const view = await render(value);
  try {
    expect(view.container.querySelector("[role=header]")?.textContent).toBe("Model & reasoning");
    const tabs = [...view.container.querySelectorAll<HTMLButtonElement>("[role=tab]")];
    expect(tabs.map((tab) => tab.getAttribute("aria-label"))).toEqual(["Favorites", "Claude", "Codex"]);
    expect(tabs.find((tab) => tab.getAttribute("aria-selected") === "true")?.getAttribute("aria-label")).toBe("Codex");
    expect(view.container.querySelector("input")?.getAttribute("placeholder")).toBe("Search Codex models");
    const rows = [...view.container.querySelectorAll<HTMLButtonElement>("[role=radio]")];
    expect(rows.map((row) => row.getAttribute("aria-checked"))).toEqual(["true", "false"]);
    expect(view.container.querySelector('[data-symbol="checkmark"]')).toBeNull();
    expect(view.container.textContent).toContain("Default");
    expect(view.container.querySelector("[data-deck-slider]")).not.toBeNull();
    expect(view.container.querySelector("[data-footer]")).not.toBeNull();

    await act(() => rows[1]?.click());
    expect(value.selectModel).toHaveBeenCalledWith(terra);
    expect(view.onClose).not.toHaveBeenCalled();

    await act(() => tabs[1]?.click());
    expect(value.setProviderFilter).toHaveBeenCalledWith("claudeAgent");
    expect(value.setFavoritesOnly).toHaveBeenCalledWith(false);
    expect(value.setSearchQuery).toHaveBeenCalledWith("");
    await act(() => tabs[0]?.click());
    expect(value.setFavoritesOnly).toHaveBeenCalledWith(true);

    await act(() => view.container.querySelector<HTMLButtonElement>('[aria-label="Back to reasoning"]')?.click());
    expect(view.onCollapse).toHaveBeenCalledOnce();
    await act(() => view.container.querySelector<HTMLButtonElement>('[aria-label="Close"]')?.click());
    expect(view.onClose).toHaveBeenCalledOnce();
  } finally {
    await act(() => view.root.unmount());
  }
});

it("gives the thumb zone to the keyboard while searching and names an empty result", async () => {
  ui.keyboard = 336;
  const view = await render(fakeSession({ searchQuery: "zzz" }));
  try {
    expect(view.container.querySelector("[data-deck-slider]")).toBeNull();
    expect(view.container.querySelector("[data-footer]")).toBeNull();
    expect(view.container.textContent).toContain("No matching models");
    expect(view.container.querySelector('[aria-label="Clear model search"]')).not.toBeNull();
  } finally {
    await act(() => view.root.unmount());
  }
});
it("keeps a bot's inherited model choice at the top and names sub-provider routes", async () => {
  const select = vi.fn();
  const routed = model("codex", "Codex", "gpt-6.1-terra-or", "GPT-6.1 Terra", { subtitle: "OpenRouter" });
  const value = fakeSession({
    inheritedModelChoice: { label: "Same as GOAT Bot", selected: true, select },
    providerGroups: [{ providerKey: "codex", providerLabel: "Codex", models: [astra, routed] }],
    isApplied: () => false,
  });
  const view = await render(value);
  try {
    const radios = [...view.container.querySelectorAll<HTMLButtonElement>("[role=radio]")];
    expect(radios[0]?.getAttribute("aria-label")).toBe("Same as GOAT Bot");
    expect(radios[0]?.getAttribute("aria-checked")).toBe("true");
    await act(() => radios[0]?.click());
    expect(select).toHaveBeenCalledOnce();
    expect(view.onClose).not.toHaveBeenCalled();
    expect(radios[2]?.textContent).toContain("OpenRouter");
  } finally {
    await act(() => view.root.unmount());
  }
});

it("keeps Android formSheet vertical scroll nested-enabled without RefreshControl or remounting on tab switch", async () => {
  ui.platform = "android";
  const view = await render(fakeSession());
  try {
    expect(ui.dockProps?.nestedScrollEnabled).toBe(false);
    expect(ui.listProps?.nestedScrollEnabled).toBe(true);
    expect(ui.listProps?.refreshControl).toBeUndefined();
    expect(ui.listMounts).toBe(1);

    // Switching provider tabs must reuse the same LegendList so Android BottomSheetBehavior
    // does not lose its nestedScrollingChildRef to a detached ScrollView.
    session.current = fakeSession({ providerFilter: "claudeAgent" });
    await act(() =>
      view.root.render(
        <ThreadSettingsModelStage height={675} onCollapse={view.onCollapse} onClose={view.onClose} />,
      ),
    );
    expect(ui.listMounts).toBe(1);
    expect(ui.scrollToOffset).toHaveBeenCalledWith({ offset: 0, animated: false });
  } finally {
    await act(() => view.root.unmount());
  }
});

it("keeps pull-to-refresh enabled on iOS", async () => {
  ui.platform = "ios";
  const view = await render(fakeSession());
  try {
    expect(ui.listProps?.refreshControl).toBeDefined();
  } finally {
    await act(() => view.root.unmount());
  }
});
