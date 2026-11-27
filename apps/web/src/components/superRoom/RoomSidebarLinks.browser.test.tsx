import { expect, it, vi } from "vite-plus/test";
import { render } from "../../../test/render";
import { RoomSidebarLinks } from "./RoomSidebarLinks";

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
