import "~/index.css";
import { GTProvider } from "gt-react";
import chinese from "../../i18n/translations/zh.json";
import { page, userEvent } from "vite-plus/test/browser";
import { expect, it, vi } from "vite-plus/test";
import { RegistryContext } from "@effect/atom-react";
import { DEFAULT_CLIENT_SETTINGS, type AuthSessionState, EnvironmentId } from "@goat/contracts";
import { Atom, AsyncResult } from "effect/reactivity";
import { appAtomRegistry } from "../../rpc/atomRegistry";
import { act, render } from "../../../test/render";
import {
  __resetClientSettingsPersistenceForTests,
  ensureClientSettingsHydrated,
} from "../../hooks/useSettings";
import { RoomSidebarLinks } from "./RoomSidebarLinks";

const { read, change, download } = vi.hoisted(() => ({
  read: vi.fn(),
  change: vi.fn(),
  download: vi.fn(),
}));
const clipboard = vi.hoisted(() => vi.fn());
vi.mock("../../hooks/useCopyToClipboard", async (load) => ({
  ...(await load<typeof import("../../hooks/useCopyToClipboard")>()),
  writeTextToClipboard: clipboard,
}));
vi.mock("../../proposedPlan", () => ({ downloadPlanAsTextFile: download }));
vi.mock("./roomCommands", () => ({ readRoom: "read", changeRoom: "change" }));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: (cmd: string) => (cmd === "read" ? read : change),
}));
const roomSession = Atom.family((_id: EnvironmentId) =>
  Atom.make<AsyncResult.AsyncResult<AuthSessionState>>(session(["orchestration:operate"])),
);
function session(scopes: NonNullable<AuthSessionState["scopes"]>) {
  return AsyncResult.success<AuthSessionState>({
    authenticated: true,
    scopes,
    auth: {
      policy: "remote-reachable",
      bootstrapMethods: ["one-time-token"],
      sessionMethods: ["bearer-access-token"],
      sessionCookieName: "t3_session",
    },
  });
}
vi.mock(import("@goat/client-runtime/state/session"), async (load) => {
  const actual = await load();
  return {
    ...actual,
    createEnvironmentSessionAtoms: (runtime) => ({
      ...actual.createEnvironmentSessionAtoms(runtime),
      sessionStateAtom: (id: EnvironmentId) => roomSession(id),
    }),
  };
});
const fixture = vi.hoisted(() => ({ archived: false, extraTitles: [] as string[] }));
vi.mock("./roomDirectory", () => ({
  useSuperRooms: () => [
    ...fixture.extraTitles.map((title, i) => ({
      environmentId: "remote",
      projectId: "docs",
      roomId: "sample-" + i,
      title,
      archived: i === fixture.extraTitles.length - 1,
      memberThreadIds: [],
    })),
    { environmentId: "local", projectId: "scratch", memberThreadIds: ["c", "o", "d", "m"] },
    {
      environmentId: "remote",
      projectId: "docs",
      roomId: "room-b",
      title: null,
      archived: fixture.archived,
      memberThreadIds: [],
    },
  ],
}));
vi.mock("../../state/entities", () => ({
  useProjects: () => [
    { environmentId: "local", id: "scratch", title: "No project", isScratch: true },
    { environmentId: "remote", id: "docs", title: "Docs" },
  ],
}));

it("opens a single room for four member threads and respects the selected project scope", async () => {
  await using screen = await render(<RoomSidebarLinks scope={new Set(["local:scratch"])} />);
  const links = screen.getByRole("link");
  await expect.element(links).toHaveTextContent("Super room");
  expect(links.elements()).toHaveLength(1);
  await expect.element(links).toHaveAttribute("href", "/super-room/local/scratch");
  await screen.rerender(<RoomSidebarLinks query="Docs" />);
  await expect.element(links).toHaveTextContent("Super room · Docs");
});

it("offers a room action on right click and suppresses the text editing menu", async () => {
  await using screen = await render(<RoomSidebarLinks query="Docs" />);
  const link = screen.getByRole("link").element();
  expect(
    link.dispatchEvent(
      new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 40, clientY: 60 }),
    ),
  ).toBe(false);
  const menu = page.getByRole("menu", { name: "Super room · Docs" });
  await expect.element(menu).toBeVisible();
  expect(
    menu
      .getByRole("menuitem")
      .elements()
      .map((el) => el.textContent),
  ).toEqual([
    "Open",
    "Pin",
    "Rename Super room",
    "New chat with same members",
    "Copy conversation",
    "Export file (.md)",
    "Archive",
  ]);
  await userEvent.keyboard("{Escape}");
  await expect.element(menu).not.toBeInTheDocument();
  (link as HTMLElement).focus();
  await userEvent.keyboard("{Shift>}{F10}{/Shift}");
  await expect.element(menu).toBeVisible();
  await userEvent.keyboard("{Escape}");
});

it("updates the open menu when the session grant arrives or is revoked", async () => {
  const permission = roomSession(EnvironmentId.make("remote"));
  const release = appAtomRegistry.mount(permission);
  try {
    appAtomRegistry.set(permission, AsyncResult.initial());
    await using screen = await render(
      <RegistryContext.Provider value={appAtomRegistry}>
        <RoomSidebarLinks query="Docs" />
      </RegistryContext.Provider>,
    );
    await screen.getByRole("link").click({ button: "right" });
    await expect.element(page.getByRole("menu")).toBeVisible();
    const rename = page.getByRole("menuitem", { name: "Rename Super room" });
    await expect.element(rename).not.toBeInTheDocument();
    await act(() => appAtomRegistry.set(permission, session(["orchestration:operate"])));
    await expect.element(rename).toBeVisible();
    await act(() => appAtomRegistry.set(permission, session(["orchestration:read"])));
    await expect.element(rename).not.toBeInTheDocument();
  } finally {
    release();
  }
});

it("renames and exports the selected room including older pages", async () => {
  await using screen = await render(<RoomSidebarLinks query="Docs" />);
  const menu = async (label: string) => {
    await screen.getByRole("link").click({ button: "right" });
    await page.getByRole("menuitem", { name: label }).click();
  };
  change.mockResolvedValue({ _tag: "Success" });
  await menu("Rename Super room");
  const input = screen.getByRole("textbox");
  await expect.element(screen.getByRole("button", { name: "Save" })).not.toBeInTheDocument();
  await expect.element(screen.getByRole("button", { name: "Cancel" })).not.toBeInTheDocument();
  await input.fill("架构");
  input.element().dispatchEvent(
    new KeyboardEvent("keydown", {
      key: "Enter",
      isComposing: true,
      bubbles: true,
    }),
  );
  expect(change).not.toHaveBeenCalled();
  await userEvent.keyboard("{Escape}");
  await expect.element(input).not.toBeInTheDocument();
  expect(change).not.toHaveBeenCalled();
  await menu("Rename Super room");
  await input.fill("Architecture");
  await userEvent.keyboard("{Enter}");
  const target = { projectId: "docs", roomId: "room-b" };
  expect(change).toHaveBeenCalledWith({
    environmentId: "remote",
    input: { ...target, change: { kind: "rename", title: "Architecture" } },
  });
  const historyPage = (messages: unknown[]) => ({
    _tag: "Success",
    value: { providers: [], members: [], messages },
  });
  const message = (seq: number) => ({ seq, author: null, text: "**Message " + seq + "**" });
  read
    .mockResolvedValueOnce(historyPage(Array.from({ length: 50 }, (_, i) => message(i + 2))))
    .mockResolvedValueOnce(historyPage([message(1)]));
  await menu("Export file (.md)");
  await vi.waitFor(() => expect(download).toHaveBeenCalledOnce());
  expect(read.mock.calls.map(([args]) => args)).toEqual([
    { environmentId: "remote", input: target },
    { environmentId: "remote", input: { ...target, before: 2 } },
  ]);
  read
    .mockResolvedValueOnce(historyPage(Array.from({ length: 50 }, (_, i) => message(i + 2))))
    .mockResolvedValueOnce(historyPage([message(1)]));
  await menu("Copy conversation");
  await vi.waitFor(() => expect(clipboard).toHaveBeenCalledWith(download.mock.calls[0]![1]));
  const [filename, text] = download.mock.calls[0]!;
  expect(filename).toMatch(/\.md$/);
  expect(text.match(/\*\*Message (\d+)\*\*/g)).toEqual(
    Array.from({ length: 51 }, (_, i) => message(i + 1).text),
  );
});

it("keeps the pinned room first after reopening the sidebar", async () => {
  await using screen = await render(<RoomSidebarLinks />);
  const docs = screen.getByRole("link", { name: "Super room · Docs" });
  const toggle = async (label: string) => {
    await docs.click({ button: "right" });
    await page.getByRole("menuitem", { name: label }).click();
  };
  await toggle("Pin");
  await vi.waitFor(() => expect(screen.getByRole("link").elements()[0]).toBe(docs.element()));
  await screen.rerender(<RoomSidebarLinks key="reopened" />);
  expect(screen.getByRole("link").elements()[0]).toBe(docs.element());
  await toggle("Unpin");
  await vi.waitFor(() => expect(screen.getByRole("link").elements()[1]).toBe(docs.element()));
});

it("migrates a legacy pin and restores a saved unpin with a fresh settings store", async () => {
  const key = JSON.stringify(["remote", "docs", "room-b"]);
  const legacy = "goat.superRoom.pinned";
  localStorage.setItem(legacy, JSON.stringify([key]));
  try {
    // Start with a profile that predates file-backed room pins.
    const { ensureLocalApi } = await import("../../localApi");
    const persistence = ensureLocalApi().persistence;
    const { superRoomPins: _previous, ...settings } =
      (await persistence.getClientSettings()) ?? DEFAULT_CLIENT_SETTINGS;
    await persistence.setClientSettings(settings);
    __resetClientSettingsPersistenceForTests();
    {
      await using screen = await render(<RoomSidebarLinks />);
      const docs = screen.getByRole("link", { name: "Super room · Docs" });
      await vi.waitFor(async () =>
        expect((await persistence.getClientSettings())?.superRoomPins).toEqual([key]),
      );
      expect(screen.getByRole("link").elements()[0]).toBe(docs.element());
      await docs.click({ button: "right" });
      await page.getByRole("menuitem", { name: "Unpin" }).click();
      await vi.waitFor(async () =>
        expect((await persistence.getClientSettings())?.superRoomPins).toEqual([]),
      );
    }
    __resetClientSettingsPersistenceForTests();
    await ensureClientSettingsHydrated();
    await using screen = await render(<RoomSidebarLinks />);
    const docs = screen.getByRole("link", { name: "Super room · Docs" });
    expect(screen.getByRole("link").elements()[1]).toBe(docs.element());
  } finally {
    localStorage.removeItem(legacy);
  }
});

it("can restore a room from the archive section", async () => {
  fixture.archived = true;
  try {
    await using screen = await render(<RoomSidebarLinks />);
    await screen.getByText("Archived group chats (1)").click();
    const room = screen.getByRole("link", { name: "Super room · Docs" });
    change.mockResolvedValueOnce({ _tag: "Success" });
    await room.click({ button: "right" });
    await page.getByRole("menuitem", { name: "Unarchive" }).click();
    await vi.waitFor(() =>
      expect(change).toHaveBeenCalledWith({
        environmentId: "remote",
        input: {
          projectId: "docs",
          roomId: "room-b",
          change: { kind: "archive", archived: false },
        },
      }),
    );
    fixture.archived = false;
    await screen.rerender(<RoomSidebarLinks />);
    await expect.element(room).toBeVisible();
    expect(screen.getByText("Archived group chats (1)").elements()).toHaveLength(0);
  } finally {
    fixture.archived = false;
  }
});

it("renders localized menu items in the active theme", async () => {
  const root = document.documentElement;
  const classes = root.className;
  const view = (locale: string) => (
    <GTProvider locale={locale} translations={{ en: {}, zh: chinese }}>
      <RoomSidebarLinks query="Docs" />
    </GTProvider>
  );
  await using screen = await render(view("en"));
  const backgrounds = [];
  try {
    for (const [locale, theme, label] of [
      ["en", "light", "Copy conversation"],
      ["zh", "dark", "复制对话内容"],
    ] as const) {
      root.classList.remove("light", "dark");
      root.classList.add(theme);
      await screen.rerender(view(locale));
      await screen.getByRole("link").click({ button: "right" });
      const menu = page.getByRole("menu");
      await expect.element(menu.getByRole("menuitem", { name: label })).toBeVisible();
      backgrounds.push(getComputedStyle(menu.element()).backgroundColor);
      await userEvent.keyboard("{Escape}");
    }
    expect(backgrounds[1]).not.toEqual(backgrounds[0]);
  } finally {
    root.className = classes;
  }
});

it("separates pinned and neighboring rooms and reserves space for the pin in a narrow sidebar", async () => {
  const longTitle = "Super 群聊 · 跨平台客户端发布前回归与交付验收";
  fixture.extraTitles = ["设计讨论", longTitle, "Interface review", "客户端联调", "已完成的验收"];
  try {
    await using screen = await render(
      <div style={{ width: 224 }} className="bg-sidebar text-sidebar-foreground">
        <GTProvider locale="zh" translations={{ zh: chinese }}>
          <RoomSidebarLinks />
        </GTProvider>
      </div>,
    );
    const pinned = screen.getByRole("link", { name: longTitle });
    const neighbor = screen.getByRole("link", { name: "设计讨论" });
    await pinned.click({ button: "right" });
    await page.getByRole("menuitem", { name: "置顶", exact: true }).click();
    await neighbor.hover();
    const first = pinned.element();
    const second = neighbor.element();
    expect(screen.getByRole("link").elements()[0]).toBe(first);
    const text = first.querySelector("span")!;
    expect(text.scrollWidth).toBeGreaterThan(text.clientWidth);
    const icon = first.querySelector("svg:last-child")!;
    expect(icon.getBoundingClientRect().left).toBeGreaterThan(text.getBoundingClientRect().right);
    expect(
      second.getBoundingClientRect().top - first.getBoundingClientRect().bottom,
    ).toBeGreaterThanOrEqual(4);
  } finally {
    fixture.extraTitles = [];
  }
});
