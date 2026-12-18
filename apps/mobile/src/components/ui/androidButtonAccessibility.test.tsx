import type { ReactNode } from "react";
import { act, useEffect } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

// The accessibility tree Android builds. A React Native view is a control when it has the button
// role; importantForAccessibility="no-hide-descendants" (data-hidden) removes the React Native
// views under it. A Compose button is a separate host whose node always stays (data-compose).
// Activating a node runs only that node's own action, as TalkBack and automation clicks do.
type NodeProps = {
  children?: ReactNode;
  ref?: unknown;
  className?: string;
  accessible?: boolean;
  accessibilityRole?: string;
  accessibilityLabel?: string;
  accessibilityState?: { selected?: boolean };
  accessibilityActions?: ReadonlyArray<{ name: string }>;
  importantForAccessibility?: string;
  onLayout?: (event: { nativeEvent: { layout: { x: number; y: number; width: number; height: number } } }) => void;
  onPress?: () => void;
  onAccessibilityAction?: (event: { nativeEvent: { actionName: string } }) => void;
};
vi.mock("react-native", () => {
  const Node = (props: NodeProps) => {
    // Like a native view, it lays out once when it mounts.
    useEffect(() => props.onLayout?.({ nativeEvent: { layout: { x: 0, y: 0, width: 400, height: 64 } } }), []);
    const activate =
      props.onPress ??
      (props.accessibilityActions?.some((action) => action.name === "activate")
        ? () => props.onAccessibilityAction?.({ nativeEvent: { actionName: "activate" } })
        : undefined);
    return (
      <div
        ref={props.ref as never}
        data-overlay={props.className?.includes("inset-0") ? "" : undefined}
        data-role={props.accessible === false ? undefined : props.accessibilityRole}
        data-label={props.accessibilityLabel}
        data-selected={props.accessibilityState?.selected === true ? "" : undefined}
        data-hidden={props.importantForAccessibility === "no-hide-descendants" ? "" : undefined}
        onClick={(event) => {
          event.stopPropagation();
          activate?.();
        }}
      >
        {props.children}
      </div>
    );
  };
  const Modal = ({ children }: { children?: ReactNode }) => children;
  return {
    View: Node,
    Pressable: Node,
    ScrollView: Node,
    Modal,
    Platform: { OS: "android" },
    useWindowDimensions: () => ({ width: 412, height: 915, fontScale: 1, scale: 2.625 }),
  };
});
// Material buttons publish a Role.Button node and toggle buttons a checkable (toggleable) node;
// either is labelled only by a semantics({ contentDescription }) modifier.
vi.mock("@expo/ui/jetpack-compose", () => {
  const pass = ({ children }: { children?: ReactNode }) => children;
  type ComposeProps = {
    children?: ReactNode;
    enabled?: boolean;
    modifiers?: ReadonlyArray<{ contentDescription?: string }>;
  };
  const label = (props: ComposeProps) =>
    props.modifiers?.find((modifier) => modifier.contentDescription)?.contentDescription;
  const ComposeButton = (props: ComposeProps & { onClick?: () => void }) => (
    <div
      data-compose=""
      data-role="button"
      data-label={label(props)}
      onClick={(event) => {
        event.stopPropagation();
        if (props.enabled !== false) props.onClick?.();
      }}
    >
      {props.children}
    </div>
  );
  const ComposeToggle = (
    props: ComposeProps & { checked: boolean; onCheckedChange?: (checked: boolean) => void },
  ) => (
    <div
      data-compose=""
      data-role="toggle"
      data-label={label(props)}
      data-checked={String(props.checked)}
      onClick={(event) => {
        event.stopPropagation();
        if (props.enabled !== false) props.onCheckedChange?.(!props.checked);
      }}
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
    IconToggleButton: ComposeToggle,
    FilledIconToggleButton: ComposeToggle,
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
vi.mock("./AppText", () => ({ AppText: () => null }));
vi.mock("./Button", () => ({ Button: () => null }));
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
// The Android build resolves these to their .android files.
vi.mock("./IconButton", () => import("./IconButton.android"));
vi.mock("./Menu", () => import("./Menu.android"));
vi.mock("../../features/settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({ themeVariables: {} }),
}));
vi.mock("../../features/settings/appearance/useScaledTextRole", () => ({
  useScaledTextRole: () => ({}),
}));
vi.mock("expo-haptics", () => ({ impactAsync: () => undefined, ImpactFeedbackStyle: {} }));
vi.mock("react-native-keyboard-controller", () => ({
  KeyboardController: { isVisible: () => false },
  useKeyboardState: (pick: (state: { isVisible: boolean; height: number }) => unknown) =>
    pick({ isVisible: false, height: 0 }),
}));
vi.mock("../../lib/backHandler", () => ({ useHardwareBack: () => {} }));
vi.mock("./OverlayPortal", () => ({
  OverlayPortal: ({ children }: { children: ReactNode }) => children,
}));
vi.mock("./MenuPopup", () => ({
  MenuPopup: (props: { actions: ReadonlyArray<{ title: string }> }) => (
    <div role="menu">
      {props.actions.map((action) => (
        <span key={action.title}>{action.title}</span>
      ))}
    </div>
  ),
}));
// The thread inspector's history menu, rendered as a real call site.
vi.mock("@effect/atom-react", () => ({ useAtomValue: () => true }));
vi.mock("@goat2/client-runtime/state/computer-use-history", () => ({
  createComputerUseHistoryCommand: () => ({ permissionAtom: () => ({}) }),
}));
vi.mock("../../connection/runtime", () => ({ connectionAtomRuntime: {} }));
vi.mock("../../features/threads/ThreadComputerUseHistory", () => ({
  ThreadComputerUseHistory: () => null,
}));
vi.mock("./useToolbarLayout", () => ({
  useToolbarLayout: () => ({ paddingTop: 0, paddingBottom: 0 }),
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 0, left: 0 }),
}));
vi.mock("../../native/StackHeader", () => ({ NativeStackScreenOptions: () => null }));
vi.mock("../../features/layout/workspace-sidebar-toolbar", () => ({
  AndroidWorkspaceSidebarButton: () => null,
}));
vi.mock("./SearchField", () => ({ SearchField: () => null }));
vi.mock("./AppActivityIndicator", () => ({ AppActivityIndicator: () => null }));
// The app bar's header menus, rendered as a real call site: the real header splits its actions and
// merges a trailing ellipsis menu into its overflow button; the Material bar only lays out the
// action controls here.
vi.mock("./NativeAppBar.android", () => ({
  NativeAppBar: (props: { actions?: ReactNode }) => props.actions ?? null,
}));
import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import { Pressable } from "react-native";
import { ThreadInspectorHistory } from "../../features/threads/useThreadHistoryMenu";
import { AndroidAnchoredMenu } from "./AndroidAnchoredMenu";
import { AppBar } from "./AppBar.android";
import { FloatingActionButton } from "./FloatingActionButton.android";
import { IconButton } from "./IconButton.android";
import { Menu } from "./Menu.android";

/** Every node Android exposes that TalkBack or automation can activate. */
function accessibleControls(container: HTMLElement) {
  return [...container.querySelectorAll<HTMLElement>("[data-role]")].filter(
    (node) =>
      node.hasAttribute("data-compose") || node.parentElement?.closest("[data-hidden]") === null,
  );
}

const mounted: Array<() => void> = [];
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  // The anchor and the overlay measure themselves to place an opened menu.
  Object.defineProperty(HTMLElement.prototype, "measureInWindow", {
    configurable: true,
    value(this: HTMLElement, done: (x: number, y: number, w: number, h: number) => void) {
      if (this.hasAttribute("data-overlay")) done(0, 0, 400, 800);
      else done(300, 8, 48, 48);
    },
  });
});
afterEach(() => {
  for (const unmount of mounted.splice(0)) unmount();
  Reflect.deleteProperty(HTMLElement.prototype, "measureInWindow");
});

function render(element: ReactNode) {
  const container = document.createElement("div");
  const root = createRoot(container);
  act(() => root.render(element));
  mounted.push(() => act(() => root.unmount()));
  return container;
}

/** Asserts Android exposes exactly one control, with this label, and returns it. */
function expectOneControl(container: HTMLElement, label: string) {
  const controls = accessibleControls(container);
  expect(controls.map((node) => node.dataset.label ?? "")).toEqual([label]);
  return controls[0]!;
}

function activate(node: HTMLElement) {
  act(() => node.click());
}

function menuItems(container: HTMLElement) {
  return [...container.querySelectorAll('[role="menu"] span')].map((item) => item.textContent);
}

it.each(["standard", "primary", "tonal", "danger"] as const)(
  "an Android %s icon button exposes one labelled button that runs its action",
  (variant) => {
    const onPress = vi.fn();
    const container = render(
      <IconButton
        icon="ellipsis"
        accessibilityLabel="More actions"
        variant={variant}
        onPress={onPress}
      />,
    );
    const button = expectOneControl(container, "More actions");
    expect(button.dataset.role).toBe("button");
    activate(button);
    expect(onPress).toHaveBeenCalledTimes(1);
  },
);

it("a disabled Android icon button exposes one button that does nothing", () => {
  const onPress = vi.fn();
  const container = render(
    <IconButton icon="trash" accessibilityLabel="Delete" disabled onPress={onPress} />,
  );
  activate(expectOneControl(container, "Delete"));
  expect(onPress).not.toHaveBeenCalled();
});

it.each([
  ["standard", true],
  ["standard", false],
  ["tonal", true],
  ["tonal", false],
] as const)(
  "an Android %s toggle icon button (selected %s) exposes one labelled toggle with that state",
  (variant, selected) => {
    const onPress = vi.fn();
    const container = render(
      <IconButton
        icon="chevron.left.forwardslash.chevron.right"
        accessibilityLabel="Show markdown"
        variant={variant}
        selected={selected}
        onPress={onPress}
      />,
    );
    const toggle = expectOneControl(container, "Show markdown");
    expect(toggle.dataset.role).toBe("toggle");
    expect(toggle.dataset.checked).toBe(String(selected));
    activate(toggle);
    expect(onPress).toHaveBeenCalledTimes(1);
  },
);

it.each([
  ["standard", undefined],
  ["large", "large"],
  ["extended", "extended"],
] as const)(
  "an Android %s floating action button exposes one labelled button that runs its action",
  (_name, variant) => {
    const onPress = vi.fn();
    const container = render(
      <FloatingActionButton icon="plus" label="New thread" variant={variant} onPress={onPress} />,
    );
    activate(expectOneControl(container, "New thread"));
    expect(onPress).toHaveBeenCalledTimes(1);
  },
);

it("an Android menu anchor around a labelled view is the one button and opens the menu", () => {
  const container = render(
    <AndroidAnchoredMenu actions={[{ id: "wrap", title: "Word wrap" }]}>
      <Pressable accessibilityRole="button" accessibilityLabel="Guide options" />
    </AndroidAnchoredMenu>,
  );
  activate(expectOneControl(container, "Guide options"));
  expect(menuItems(container)).toEqual(["Word wrap"]);
});

it.each([undefined, true, false])(
  "an Android icon button that opens a menu (selected %s) is the one control and opens it",
  (selected) => {
    const container = render(
      <AndroidAnchoredMenu actions={[{ id: "hide-tests", title: "Hide test files" }]}>
        {(open) => (
          <IconButton
            icon="line.3.horizontal.decrease"
            accessibilityLabel="Filter review files"
            selected={selected}
            onPress={open}
          />
        )}
      </AndroidAnchoredMenu>,
    );
    const trigger = expectOneControl(container, "Filter review files");
    expect(trigger.dataset.checked).toBe(selected === undefined ? undefined : String(selected));
    expect(menuItems(container)).toEqual([]);
    activate(trigger);
    expect(menuItems(container)).toEqual(["Hide test files"]);
  },
);

it("an Android Menu labelled by its owner is the one button and opens the menu", () => {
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
  activate(expectOneControl(container, "Filter usage environments"));
  expect(menuItems(container)).toEqual(["All environments"]);
});

it("the Android thread actions menu is one button that opens the menu", () => {
  const container = render(
    <ThreadInspectorHistory
      environmentId={"environment-1" as EnvironmentId}
      threadId={"thread-1" as ThreadId}
    />,
  );
  activate(expectOneControl(container, "Thread actions"));
  expect(menuItems(container)).toEqual(["Computer use history"]);
});

it("an Android app bar header menu is one button that opens the menu", () => {
  const container = render(
    <AppBar
      title="Notes"
      sidebar={false}
      menus={[
        {
          title: "Sort notes",
          icon: "ellipsis",
          items: [{ id: "recent", title: "Most recent", onPress: () => {} }],
        },
      ]}
    />,
  );
  activate(expectOneControl(container, "Sort notes"));
  expect(menuItems(container)).toEqual(["Most recent"]);
});
