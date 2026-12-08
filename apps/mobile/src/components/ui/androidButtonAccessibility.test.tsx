import type { ReactNode } from "react";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

// Each mock renders the accessibility facts Android sees: a role, a label, a selected state and
// importantForAccessibility="no-hide-descendants" (data-hidden).
type NodeProps = {
  children?: ReactNode;
  ref?: unknown;
  accessibilityRole?: string;
  accessibilityLabel?: string;
  accessibilityState?: { selected?: boolean };
  importantForAccessibility?: string;
  onPress?: () => void;
};
vi.mock("react-native", () => {
  const Node = (props: NodeProps) => (
    <div
      ref={props.ref as never}
      data-role={props.accessibilityRole}
      data-label={props.accessibilityLabel}
      data-selected={props.accessibilityState?.selected === true ? "" : undefined}
      data-hidden={props.importantForAccessibility === "no-hide-descendants" ? "" : undefined}
      onClick={props.onPress}
    >
      {props.children}
    </div>
  );
  return { View: Node, Pressable: Node, ScrollView: Node };
});
// Material buttons in Compose always publish their own Role.Button node, labelled only by a
// semantics({ contentDescription }) modifier.
vi.mock("@expo/ui/jetpack-compose", () => {
  const pass = ({ children }: { children?: ReactNode }) => children;
  const ComposeButton = (props: {
    children?: ReactNode;
    modifiers?: ReadonlyArray<{ contentDescription?: string }>;
  }) => (
    <div
      data-compose=""
      data-role="button"
      data-label={
        props.modifiers?.find((modifier) => modifier.contentDescription)?.contentDescription
      }
    >
      {props.children}
    </div>
  );
  const withSlots = () => Object.assign(ComposeButton.bind(null), { Icon: pass, Text: pass });
  return {
    Box: pass,
    Text: pass,
    IconButton: ComposeButton,
    FilledIconButton: ComposeButton,
    FilledTonalIconButton: ComposeButton,
    FloatingActionButton: withSlots(),
    ExtendedFloatingActionButton: withSlots(),
    LargeFloatingActionButton: withSlots(),
  };
});
vi.mock("@expo/ui/jetpack-compose/modifiers", () => ({
  defaultMinSize: () => ({}),
  height: () => ({}),
  semantics: (params: { contentDescription?: string }) => params,
  size: () => ({}),
  width: () => ({}),
}));
vi.mock("./NativeThemeHost.android", () => ({
  NativeThemeHost: ({ children }: { children?: ReactNode }) => children,
}));
vi.mock("./AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("./useControlTheme", () => ({ useControlTheme: () => ({ colors: {} }) }));
vi.mock("./useAndroidControlSizing", () => ({
  useAndroidControlSizing: () => ({
    scale: 1,
    iconSize: 24,
    buttonSize: 48,
    fabSize: 56,
    largeFabSize: 96,
    menuWidth: 200,
    menuItemHeight: 48,
  }),
}));
vi.mock("../../features/settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({ themeVariables: {} }),
}));
vi.mock("../../features/settings/appearance/useScaledTextRole", () => ({
  useScaledTextRole: () => ({}),
}));
vi.mock("expo-haptics", () => ({ impactAsync: () => undefined, ImpactFeedbackStyle: {} }));
vi.mock("react-native-keyboard-controller", () => ({
  useKeyboardState: (pick: (state: { isVisible: boolean; height: number }) => unknown) =>
    pick({ isVisible: false, height: 0 }),
}));
vi.mock("../../lib/backHandler", () => ({ useHardwareBack: () => {} }));
vi.mock("./OverlayPortal", () => ({
  OverlayPortal: ({ children }: { children: ReactNode }) => children,
}));
vi.mock("./MenuPopup", () => ({ MenuPopup: () => null }));
import { Pressable } from "react-native";
import { AndroidAnchoredMenu } from "./AndroidAnchoredMenu";
import { FloatingActionButton } from "./FloatingActionButton.android";
import { IconButton } from "./IconButton.android";
import { Menu } from "./Menu.android";

/**
 * The button nodes Android exposes. A hidden React Native parent removes the React Native views
 * under it, but a Compose host still publishes its own semantics nodes, so those always count.
 */
function exposedButtons(container: HTMLElement) {
  return [...container.querySelectorAll<HTMLElement>('[data-role="button"]')].filter(
    (node) =>
      node.hasAttribute("data-compose") || node.parentElement?.closest("[data-hidden]") === null,
  );
}

const mounted: Array<() => void> = [];
afterEach(() => {
  for (const unmount of mounted.splice(0)) unmount();
});

function render(element: ReactNode) {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const container = document.createElement("div");
  const root = createRoot(container);
  act(() => root.render(element));
  mounted.push(() => act(() => root.unmount()));
  return container;
}

function expectOneButton(container: HTMLElement, label: string) {
  const buttons = exposedButtons(container);
  expect(buttons.map((node) => node.dataset.label ?? "")).toEqual([label]);
  return buttons[0]!;
}

it.each(["standard", "primary", "tonal", "danger"] as const)(
  "an Android %s icon button exposes one labelled button node",
  (variant) => {
    const container = render(
      <IconButton
        icon="ellipsis"
        accessibilityLabel="More actions"
        variant={variant}
        onPress={() => {}}
      />,
    );
    expectOneButton(container, "More actions");
  },
);

it("an Android toggle icon button keeps announcing whether it is selected", () => {
  const container = render(
    <IconButton icon="line.3.horizontal.decrease" accessibilityLabel="Filter models" selected />,
  );
  const node = container.querySelector('[data-label="Filter models"]');
  expect(node?.getAttribute("data-role")).toBe("button");
  expect(node?.hasAttribute("data-selected")).toBe(true);
});

it.each([
  ["standard", undefined],
  ["large", "large"],
  ["extended", "extended"],
] as const)(
  "an Android %s floating action button exposes one labelled button node",
  (_name, variant) => {
    const container = render(
      <FloatingActionButton icon="plus" label="New thread" variant={variant} onPress={() => {}} />,
    );
    expectOneButton(container, "New thread");
  },
);

it("an Android menu anchor around a labelled button exposes only the anchor, with that label", () => {
  const container = render(
    <AndroidAnchoredMenu actions={[{ id: "wrap", title: "Word wrap" }]}>
      <Pressable accessibilityRole="button" accessibilityLabel="Guide options" />
    </AndroidAnchoredMenu>,
  );
  expectOneButton(container, "Guide options");
});

it("an Android menu anchor takes over the label and selection of a wrapped icon button", () => {
  function Wrapper(props: { children: ReactNode }) {
    return props.children;
  }
  const container = render(
    <AndroidAnchoredMenu actions={[{ id: "hide-tests", title: "Hide test files" }]}>
      <Wrapper>
        <IconButton
          icon="line.3.horizontal.decrease"
          accessibilityLabel="Filter review files"
          selected
        />
      </Wrapper>
    </AndroidAnchoredMenu>,
  );
  const anchor = exposedButtons(container).find((node) => !node.hasAttribute("data-compose"));
  expect(anchor?.dataset.label).toBe("Filter review files");
  expect(anchor?.hasAttribute("data-selected")).toBe(true);
});

it("an Android Menu labelled by its owner exposes one button with that label", () => {
  const container = render(
    <Menu
      accessible
      accessibilityRole="button"
      accessibilityLabel="Filter usage environments"
      actions={[{ id: "all", title: "All environments" }]}
    >
      <Pressable accessibilityRole="button" accessibilityLabel="Filter usage environments" />
    </Menu>,
  );
  expectOneButton(container, "Filter usage environments");
});
