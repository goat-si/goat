// @vitest-environment jsdom
import { act, useMemo, useReducer, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

// Owner report 2026-12-04 (TestFlight 29938977): on the phone Threads tab, Search opened the keyboard
// and filtered the list, but no search field was visible under the header row. These tests render the
// real header, search field and reducer; only React Native's primitives are replaced by DOM nodes
// that keep their style and className, so the layout rules React Native applies can be checked.

type MockProps = {
  readonly children?: ReactNode;
  readonly testID?: string;
  readonly style?: unknown;
  readonly className?: string;
};

function flatten(style: unknown): Record<string, unknown> {
  if (Array.isArray(style)) return Object.assign({}, ...style.map(flatten));
  return style && typeof style === "object" ? (style as Record<string, unknown>) : {};
}

function layoutAttributes(props: MockProps) {
  return {
    "data-testid": props.testID,
    "data-rn": "view",
    "data-class": props.className ?? "",
    "data-style": JSON.stringify(flatten(props.style)),
  };
}

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  Keyboard: { dismiss: vi.fn() },
  View: (props: MockProps) => <div {...layoutAttributes(props)}>{props.children}</div>,
  Pressable: (props: MockProps & { accessibilityLabel?: string; onPress?: () => void }) => (
    <button
      type="button"
      {...layoutAttributes(props)}
      aria-label={props.accessibilityLabel}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
  TextInput: (
    props: MockProps & {
      accessibilityLabel?: string;
      placeholder?: string;
      placeholderTextColor?: string;
      value?: string;
      autoFocus?: boolean;
      onChangeText?: (text: string) => void;
    },
  ) => (
    <input
      {...layoutAttributes(props)}
      aria-label={props.accessibilityLabel}
      placeholder={props.placeholder}
      data-placeholder-color={props.placeholderTextColor}
      data-autofocus={String(props.autoFocus === true)}
      value={props.value}
      onChange={(event) => props.onChangeText?.(event.currentTarget.value)}
    />
  ),
}));
// GlassSurface clips its content to its rounded shape (GlassSurface.tsx surfaceStyle overflow hidden).
vi.mock("../../components/ui/GlassSurface", () => ({
  GlassSurface: (props: MockProps) => (
    <div
      data-testid="glass"
      data-rn="view"
      data-class={props.className ?? ""}
      data-style={JSON.stringify({ overflow: "hidden", ...flatten(props.style) })}
    >
      {props.children}
    </div>
  ),
}));
// Each theme class resolves to a marker of its theme token, so a test can tell which color a node uses.
vi.mock("uniwind", () => ({
  useResolveClassNames: (classNames: string) => {
    const color = classNames.split(" ").find((name) => name.startsWith("text-") && !/\d/.test(name));
    return color ? { color: "theme:" + color } : {};
  },
}));
vi.mock("react-native-keyboard-controller", () => ({
  KeyboardController: { isVisible: () => false, dismiss: vi.fn() },
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 47, right: 0, bottom: 34, left: 0 }),
}));
vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({ navigate: vi.fn() }),
  useIsFocused: () => true,
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <span data-symbol={props.name} />,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode }) => <span>{props.children}</span>,
}));
vi.mock("../../components/CompactBrandTitle", () => ({
  CompactBrandTitle: () => <span>GOAT</span>,
}));
vi.mock("../home/WorkspaceConnectionTitle", () => ({
  WorkspaceConnectionTitle: (props: { brand: ReactNode }) => <div>{props.brand}</div>,
}));
vi.mock("../keyboard/hardwareKeyboardCommands", () => ({ useHardwareKeyboardCommand: () => {} }));
vi.mock("../settings/settings-navigation", () => ({ openSettings: vi.fn() }));
vi.mock("../showcase/mobilePreviewDemo", () => ({
  isMobilePreviewDemoAllowed: () => false,
  useMobilePreviewDemoState: () => ({ enabled: false, accountName: "Jun" }),
}));
// The harness below provides the workspace context itself; the saved tab order is not needed.
vi.mock("./navigation-tabs", () => ({
  useNavigationTabOrder: () => [],
  useHiddenNavigationTabs: () => [],
}));
vi.mock("./navigation-tab-order", () => ({ resolveSelectedNavigationTab: () => null }));
vi.mock("./AccountMenuPopover", () => ({
  AccountAvatarButton: () => <button type="button" aria-label="Account menu" />,
}));

import { setThreadsTabFilter, useThreadsTabFilter } from "./threadsTabFilter";
import { ThreadsTabHeader } from "./ThreadsTabHeader";
import { WorkspaceTabsContext } from "./WorkspaceTabsContext";
import {
  initialWorkspaceTabsState,
  workspaceTabsReducer,
  type WorkspaceTabsState,
} from "./workspace-tabs-state";

let root: Root | null = null;
let container: HTMLDivElement;
let latestState: WorkspaceTabsState;

function Harness() {
  const filter = useThreadsTabFilter();
  const [state, dispatch] = useReducer(workspaceTabsReducer, "threads", initialWorkspaceTabsState);
  latestState = state;
  const value = useMemo(
    () => ({
      state,
      dispatch,
      isTabActive: (tab: string) => tab === "threads",
      bottomClearance: 0,
      settingsOpen: false,
      getScrollOffset: () => 0,
      recordScrollOffset: () => {},
    }),
    [state],
  );
  return (
    <WorkspaceTabsContext value={value}>
      <output>{filter}</output>
      <ThreadsTabHeader onOpenAccountMenu={() => {}} />
    </WorkspaceTabsContext>
  );
}

function press(label: string) {
  const button = container.querySelector('button[aria-label="' + label + '"]') as HTMLButtonElement;
  expect(button, label).not.toBeNull();
  act(() => button.click());
}

function type(input: HTMLInputElement, text: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  act(() => {
    setter?.call(input, text);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

function styleOf(node: Element) {
  return JSON.parse(node.getAttribute("data-style") ?? "{}") as Record<string, unknown>;
}

function isRow(node: Element) {
  const style = styleOf(node);
  const classes = (node.getAttribute("data-class") ?? "").split(" ");
  return style.flexDirection === "row" || classes.includes("flex-row");
}

/** Grows along its parent's main axis from a zero basis (React Native's flex: 1, Tailwind's flex-1). */
function growsFromZero(node: Element) {
  const style = styleOf(node);
  const classes = (node.getAttribute("data-class") ?? "").split(" ");
  if (classes.includes("flex-1")) return true;
  return typeof style.flex === "number" && style.flex > 0 && style.flexBasis === undefined;
}

/**
 * Why each React Native ancestor would hide the field. Yoga gives a flex: 1 child of a column whose
 * height comes from its content a zero basis and nothing to grow into, so the child is drawn only as
 * its borders whatever height its style asks for. (yoga-layout 3.2.1 lays out this header's old search
 * row at 2 pt: the glass's two 1 pt borders, which looked like a divider under the row.) A fixed-height
 * ancestor that clips its overflow, other than the field's own surface, would cut it off too.
 */
function layoutProblems(field: Element, top: Element) {
  const problems: string[] = [];
  const surface = field.closest('[data-testid="glass"]');
  for (let node: Element | null = field; node && node !== top; node = node.parentElement) {
    if (node.getAttribute("data-rn") !== "view") continue;
    const parent = node.parentElement?.closest('[data-rn="view"]');
    if (!parent) break;
    const parentHeight = styleOf(parent).height;
    if (!isRow(parent) && growsFromZero(node) && typeof parentHeight !== "number") {
      problems.push("collapses: flex-1 child of a content-height column: " + node.outerHTML.slice(0, 120));
    }
    const style = styleOf(node);
    if (node !== surface && node !== field && style.overflow === "hidden" && typeof style.height === "number") {
      problems.push("clipped by a fixed-height ancestor: " + node.outerHTML.slice(0, 120));
    }
  }
  return problems;
}

function header() {
  const node = container.querySelector('[data-testid="workspace-tab-header"]');
  expect(node).not.toBeNull();
  return node!;
}

function searchField() {
  return header().querySelector('input[aria-label="Search threads"]') as HTMLInputElement | null;
}

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  act(() => root!.render(<Harness />));
});

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  container.remove();
});

describe("phone Threads header search", () => {
  it("leaves only the title row at rest and opens thread search from Terminals", () => {
    expect(header().children).toHaveLength(1);
    act(() => setThreadsTabFilter("terminals"));
    press("Search threads");
    expect(container.querySelector("output")?.textContent).toBe("all");
    expect(searchField()).not.toBeNull();
    press("Cancel search");
    expect(header().children).toHaveLength(1);
  });

  it("shows a visible, themed search field under the header row after Search is pressed", () => {
    expect(searchField()).toBeNull();

    press("Search threads");

    const field = searchField();
    expect(field).not.toBeNull();
    // Below the 52 pt top row, never inside it.
    const row = header().querySelector('[data-testid="workspace-tab-header-row"]')!;
    expect(row.contains(field)).toBe(false);
    expect(row.compareDocumentPosition(field!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    // Drawn at its own height with nothing collapsing or clipping it.
    const surface = field!.closest('[data-testid="glass"]')!;
    expect(styleOf(surface).height).toBe(48);
    expect(layoutProblems(field!, header())).toEqual([]);
    // Placeholder and typed text use the theme's text colors.
    expect(field!.placeholder).toBe("Search threads");
    expect(field!.getAttribute("data-placeholder-color")).toBe("theme:text-foreground-muted");
    expect(styleOf(field!).color).toBe("theme:text-foreground");
    expect(field!.getAttribute("data-autofocus")).toBe("true");

    type(field!, "deploy");
    expect(searchField()!.value).toBe("deploy");
    expect(latestState.tabs.threads.query).toBe("deploy");
    expect(layoutProblems(searchField()!, header())).toEqual([]);
  });

  it("hides the field and clears the query when X is pressed, as GOAT 1's search cancel does", () => {
    press("Search threads");
    type(searchField()!, "deploy");

    press("Cancel search");

    // GOAT 1: cancel resets the query to "" (v1 workspace-tabs-state.ts:101-109) and the native
    // bar's X clears its text before cancelling (v1 WorkspaceToolbar.ios.tsx:108-112).
    expect(searchField()).toBeNull();
    expect(latestState.tabs.threads).toMatchObject({ query: "", searchMode: "resting" });
    expect(container.querySelector('button[aria-label="Search threads"]')).not.toBeNull();

    press("Search threads");
    expect(searchField()!.value).toBe("");
  });
});
