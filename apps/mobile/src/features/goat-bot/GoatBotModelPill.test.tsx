import { act, type ReactNode } from "react";
import { ProviderDriverKind } from "@goat2/contracts";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const platform = vi.hoisted(() => ({ OS: "android" as "android" | "ios" }));
type Props = { children?: ReactNode; style?: unknown; className?: string };
const box = vi.hoisted(
  () =>
    (name: string) =>
    (props: { children?: import("react").ReactNode; style?: unknown; className?: string }) => (
      <div
        data-box={name}
        data-style={JSON.stringify(props.style ?? null)}
        data-class={props.className}
      >
        {props.children}
      </div>
    ),
);
vi.mock("react-native", () => ({
  Platform: platform,
  View: box("view"),
  ScrollView: box("scroll"),
  Text: (props: Props & { numberOfLines?: number; ellipsizeMode?: string }) => (
    <span
      data-class={props.className}
      data-lines={props.numberOfLines}
      data-ellipsize={props.ellipsizeMode}
    >
      {props.children}
    </span>
  ),
  TextInput: () => null,
  Pressable: (
    props: Props & { onPress?: () => void; accessibilityLabel?: string; disabled?: boolean },
  ) => (
    <button
      data-class={props.className}
      aria-label={props.accessibilityLabel}
      disabled={props.disabled}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
}));
vi.mock("react-native-reanimated", () => {
  const chain = { duration: () => chain };
  return {
    default: { View: box("animated") },
    FadeIn: chain,
    useReducedMotion: () => false,
  };
});
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <i data-symbol={props.name} />,
}));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({ appearance: { baseFontSize: 16 } }),
}));
vi.mock("../../components/ui/AndroidAnchoredMenu", () => ({
  AndroidAnchoredMenu: (props: Props & { children: (open: () => void) => ReactNode }) =>
    box("android-menu")({ ...props, children: props.children(() => {}) }),
}));
vi.mock("../../components/ui/Menu", () => ({ Menu: box("ios-menu") }));
vi.mock("../../components/ProviderIcon", () => ({
  ProviderIcon: (props: { provider: string }) => <i data-provider={props.provider} />,
}));

import { GoatBotModelPill } from "./GoatBotModelPill";

const menu = {
  label: "a-very-long-provider/model-name-that-does-not-fit-a-narrow-phone",
  accessibilityLabel: "GOAT Bot model",
  provider: null,
  title: "GOAT Bot model",
  items: [],
  opens: true,
  canChange: true,
  select: () => {},
};

async function draw(element: ReactNode) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(element));
  return { container, unmount: () => act(async () => root.unmount()) };
}

it("opens settings on press without rendering a native model menu", async () => {
  const open = vi.fn();
  const view = await draw(<GoatBotModelPill menu={menu} {...({ onOpenSettings: open } as object)} />);
  await act(() => view.container.querySelector<HTMLButtonElement>('button[aria-label="GOAT Bot model"]')?.click());
  expect(open).toHaveBeenCalledOnce();
  expect(view.container.querySelector('[data-box="ios-menu"], [data-box="android-menu"]')).toBeNull();
  await view.unmount();
});

it("lets the model menu shrink so a long model name truncates and Send stays in the row", async () => {
  for (const os of ["android", "ios"] as const) {
    platform.OS = os;
    const view = await draw(<GoatBotModelPill menu={menu} />);
    const wrapper = view.container.querySelector('[data-box="view"]');
    expect(wrapper, os).not.toBeNull();
    expect(JSON.parse(wrapper?.getAttribute("data-style") ?? "null"), os).toMatchObject({
      flexShrink: 1,
      minWidth: 0,
    });
    // The coding composer's inline control: it takes the toolbar row's free width, and its one-line
    // name gives way.
    const capped = wrapper?.querySelector('[data-box="animated"]');
    expect(JSON.parse(capped?.getAttribute("data-style") ?? "null"), os).toMatchObject({
      maxWidth: "100%",
    });
    const name = view.container.querySelector("[data-lines]");
    expect(name?.textContent, os).toBe(menu.label);
    expect(name?.getAttribute("data-lines"), os).toBe("1");
    expect(name?.getAttribute("data-ellipsize"), os).toBe("tail");
    expect(name?.closest('[data-box="animated"][data-class="min-w-0 shrink"]'), os).not.toBeNull();
    await view.unmount();
  }
});

it("draws the provider's icon before the model's name, as a coding thread's model control does", async () => {
  platform.OS = "ios";
  const view = await draw(
    <GoatBotModelPill menu={{ ...menu, provider: ProviderDriverKind.make("claudeAgent") }} />,
  );
  const control = view.container.querySelector('button[aria-label="GOAT Bot model"]');
  expect(control?.querySelector('[data-provider="claudeAgent"]')).not.toBeNull();
  await view.unmount();
  const unknown = await draw(<GoatBotModelPill menu={menu} />);
  expect(unknown.container.querySelector("[data-provider]")).toBeNull();
  await unknown.unmount();
});

it("draws a model that cannot change as a dimmed control with no menu", async () => {
  platform.OS = "ios";
  const open = vi.fn();
  const view = await draw(<GoatBotModelPill menu={{ ...menu, opens: false }} onOpenSettings={open} />);
  expect(view.container.querySelector('[data-box="ios-menu"]')).toBeNull();
  expect(view.container.querySelector<HTMLButtonElement>('button[aria-label="GOAT Bot model"]')?.disabled).toBe(true);
  await act(() => view.container.querySelector<HTMLButtonElement>('button[aria-label="GOAT Bot model"]')?.click());
  expect(open).not.toHaveBeenCalled();
  await view.unmount();
});

it("stays strictly iconOnly on a single-line row even before provider resolves, using a monochrome cpu fallback icon instead of flashing full text", async () => {
  platform.OS = "ios";
  const withProvider = await draw(
    <GoatBotModelPill
      menu={{ ...menu, provider: ProviderDriverKind.make("claudeAgent") }}
      iconOnly
    />,
  );
  expect(withProvider.container.querySelector('[data-provider="claudeAgent"]')).not.toBeNull();
  expect(withProvider.container.querySelector("[data-lines]")).toBeNull();
  expect(withProvider.container.querySelector('[data-box="ios-menu"]')).toBeNull();
  await withProvider.unmount();

  const withoutProvider = await draw(<GoatBotModelPill menu={menu} iconOnly />);
  expect(withoutProvider.container.querySelector("[data-provider]")).toBeNull();
  expect(withoutProvider.container.querySelector('[data-symbol="cpu"]')).not.toBeNull();
  expect(withoutProvider.container.querySelector("[data-lines]")).toBeNull();
  await withoutProvider.unmount();
});
