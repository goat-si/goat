import { expect, it, vi } from "vite-plus/test";
import { render } from "../../../test/render";
import { RoomSidebarLinks } from "./RoomSidebarLinks";

const showMenu = vi.hoisted(() => vi.fn());
vi.mock("../../localApi", () => ({
  readLocalApi: () => ({ contextMenu: { show: showMenu } }),
}));

vi.mock("./roomDirectory", () => ({
  useSuperRooms: () => [
    { environmentId: "local", projectId: "scratch", memberThreadIds: ["c", "o", "d", "m"] },
    { environmentId: "remote", projectId: "docs", memberThreadIds: [] },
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
  const open = vi.fn((event: Event) => event.preventDefault());
  link.addEventListener("click", open);
  const rightClick = () =>
    link.dispatchEvent(
      new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 40, clientY: 60 }),
    );
  showMenu.mockResolvedValueOnce(null);
  expect(rightClick()).toBe(false);
  expect(showMenu).toHaveBeenCalledWith([{ id: "open", label: "Open" }], { x: 40, y: 60 });
  expect(open).not.toHaveBeenCalled();
  showMenu.mockResolvedValueOnce("open");
  rightClick();
  await vi.waitFor(() => expect(open).toHaveBeenCalledOnce());
});
