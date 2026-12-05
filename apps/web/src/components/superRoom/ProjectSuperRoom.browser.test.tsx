import { EnvironmentId, ProjectId } from "@goat/contracts";
import { expect, it, vi } from "vite-plus/test";
import { page } from "vite-plus/test/browser";
import { render } from "../../../test/render";
import { RoomContent } from "./ProjectSuperRoom";

vi.mock("../../state/server", async () => {
  const { Atom } = await import("effect/reactivity");
  return {
    serverEnvironment: {
      configValueAtom: Atom.family((id: string) =>
        Atom.make(
          id === "pending"
            ? undefined
            : {
                environment: {
                  capabilities:
                    id === "supported" ? { superRoom: true, superRoomDirectory: true } : {},
                },
              },
        ),
      ),
    },
  };
});
vi.mock("./RoomPanel", () => ({
  default: ({ environmentId }: { environmentId: string }) => <p>Room for {environmentId}</p>,
}));

it("waits for the selected server to advertise room support before mounting its RPC panel", async () => {
  const room = (id: string) => (
    <RoomContent environmentId={EnvironmentId.make(id)} projectId={ProjectId.make("demo")} />
  );
  await using screen = await render(room("pending"));
  await expect.element(page.getByText("Loading…")).toBeVisible();
  await screen.rerender(room("older"));
  await expect
    .element(page.getByText("Update this environment’s GOAT server to use Super room."))
    .toBeVisible();
  expect(page.getByText(/^Room for /).elements()).toHaveLength(0);
  await screen.rerender(room("supported"));
  await expect.element(page.getByText("Room for supported")).toBeVisible();
  await screen.rerender(room("older"));
  await expect.element(page.getByText("Room for supported")).not.toBeInTheDocument();
});
