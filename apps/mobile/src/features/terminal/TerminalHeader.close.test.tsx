import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

const platform = vi.hoisted(() => ({ OS: "ios" as "ios" | "android" }));
vi.mock("react-native", () => ({ Platform: platform }));
type MenuItem = {
  readonly id: string;
  readonly title?: string;
  readonly destructive?: boolean;
  readonly disabled?: boolean;
  readonly onPress?: () => void;
  readonly items?: ReadonlyArray<MenuItem>;
};
vi.mock("../../components/ui/AppBar", () => ({
  AppBar: (props: {
    actions?: ReadonlyArray<{ accessibilityLabel: string; onPress: () => void }>;
    menus?: ReadonlyArray<{ title: string; items: ReadonlyArray<MenuItem> }>;
  }) => {
    const flat = (items: ReadonlyArray<MenuItem>): ReadonlyArray<MenuItem> =>
      items.flatMap((item) => (item.items ? flat(item.items) : [item]));
    return (
      <div>
        {props.actions?.map((action) => (
          <button key={action.accessibilityLabel} type="button" onClick={action.onPress}>
            {action.accessibilityLabel}
          </button>
        ))}
        {props.menus?.map((menu) => (
          <div key={menu.title} role="menu" aria-label={menu.title}>
            {flat(menu.items).map((item) => (
              <button
                key={item.id}
                type="button"
                role="menuitem"
                disabled={item.disabled}
                data-destructive={item.destructive ? "true" : undefined}
                onClick={item.onPress}
              >
                {item.title}
              </button>
            ))}
          </div>
        ))}
      </div>
    );
  },
}));
import { TerminalHeader } from "./TerminalHeader";

const roots: Array<ReturnType<typeof createRoot>> = [];
afterEach(async () => {
  for (const root of roots.splice(0)) await act(() => root.unmount());
  platform.OS = "ios";
});

async function renderHeader(onCloseTerminal: () => void, canOperateTerminal = true) {
  const container = document.createElement("div");
  const root = createRoot(container);
  roots.push(root);
  await act(() =>
    root.render(
      <TerminalHeader
        subtitle="goat2"
        isEnvironmentReady
        canOperateTerminal={canOperateTerminal}
        fontSize={12}
        terminalId="1"
        sessions={[
          {
            terminalId: "1",
            cwd: "/work/goat2",
            status: "running",
            hasRunningSubprocess: true,
            displayLabel: "Terminal 1",
            updatedAt: null,
          },
        ]}
        status={{ status: "running", hasRunningSubprocess: true }}
        workspaceRoot="/work/goat2"
        onBack={() => {}}
        onCloseTerminal={onCloseTerminal}
        onDecreaseFontSize={() => {}}
        onIncreaseFontSize={() => {}}
        onOpenNewTerminal={() => {}}
        onSelectTerminal={() => {}}
      />,
    ),
  );
  return container;
}

it("offers Close terminal in the iPhone terminal's options menu", async () => {
  const onCloseTerminal = vi.fn();
  const container = await renderHeader(onCloseTerminal);
  const menu = container.querySelector('[role="menu"][aria-label="Terminal options"]');
  const close = [...(menu?.querySelectorAll("button") ?? [])].find(
    (button) => button.textContent === "Close terminal",
  );
  expect(close?.dataset.destructive).toBe("true");
  await act(() => close?.click());
  expect(onCloseTerminal).toHaveBeenCalledOnce();
});

it("disables it without terminal permission", async () => {
  const container = await renderHeader(vi.fn(), false);
  const close = [...container.querySelectorAll('[role="menuitem"]')].find(
    (button) => button.textContent === "Close terminal",
  ) as HTMLButtonElement | undefined;
  expect(close?.disabled).toBe(true);
});

it("keeps Android's trash button and adds no second close to its menu", async () => {
  platform.OS = "android";
  const container = await renderHeader(vi.fn());
  const labels = [...container.querySelectorAll("button")].map((button) => button.textContent);
  expect(labels.filter((label) => label === "Close terminal")).toHaveLength(1);
  const menuItems = [...container.querySelectorAll('[role="menuitem"]')].map(
    (item) => item.textContent,
  );
  expect(menuItems).not.toContain("Close terminal");
});

it("exposes Browse mode toggle in header action and options menu when wired", async () => {
  const onToggleBrowseMode = vi.fn();
  const container = document.createElement("div");
  const root = createRoot(container);
  roots.push(root);
  await act(() =>
    root.render(
      <TerminalHeader
        subtitle="goat2"
        isEnvironmentReady
        canOperateTerminal
        browseMode={false}
        fontSize={12}
        terminalId="1"
        sessions={[]}
        status={{ status: "running", hasRunningSubprocess: false }}
        workspaceRoot="/work/goat2"
        onBack={() => {}}
        onCloseTerminal={() => {}}
        onDecreaseFontSize={() => {}}
        onIncreaseFontSize={() => {}}
        onOpenNewTerminal={() => {}}
        onSelectTerminal={() => {}}
        onToggleBrowseMode={onToggleBrowseMode}
      />,
    ),
  );
  const browseButtons = [...container.querySelectorAll("button")].filter(
    (button) => button.textContent === "Browse mode",
  );
  expect(browseButtons.length).toBeGreaterThanOrEqual(2);
  await act(() => browseButtons[0]?.click());
  expect(onToggleBrowseMode).toHaveBeenCalledOnce();
});

it("keeps Browse mode out of Android's options menu items so unified overflow never duplicates it", async () => {
  platform.OS = "android";
  const onToggleBrowseMode = vi.fn();
  const container = document.createElement("div");
  const root = createRoot(container);
  roots.push(root);
  await act(() =>
    root.render(
      <TerminalHeader
        subtitle="goat2"
        isEnvironmentReady
        canOperateTerminal
        browseMode={false}
        fontSize={12}
        terminalId="1"
        sessions={[]}
        status={{ status: "running", hasRunningSubprocess: false }}
        workspaceRoot="/work/goat2"
        onBack={() => {}}
        onCloseTerminal={() => {}}
        onDecreaseFontSize={() => {}}
        onIncreaseFontSize={() => {}}
        onOpenNewTerminal={() => {}}
        onSelectTerminal={() => {}}
        onToggleBrowseMode={onToggleBrowseMode}
      />,
    ),
  );
  const allButtons = [...container.querySelectorAll("button")].map((b) => b.textContent);
  expect(allButtons.filter((label) => label === "Browse mode")).toHaveLength(1);
  const menuItems = [...container.querySelectorAll('[role="menuitem"]')].map((i) => i.textContent);
  expect(menuItems).not.toContain("Browse mode");
});
