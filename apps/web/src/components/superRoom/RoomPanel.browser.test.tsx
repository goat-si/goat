import { EnvironmentId, ProjectId } from "@goat/contracts";
import { Cause } from "effect";
import { expect, it, vi } from "vite-plus/test";
import { act, fakeTimers, render } from "../../../test/render";
import RoomPanel from "./RoomPanel";

const { read, change } = vi.hoisted(() => ({ read: vi.fn(), change: vi.fn() }));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: (command: { label: string }) =>
    command.label === "Read Super room" ? read : change,
}));
vi.mock("@goat/client-runtime/state/runtime", async (importActual) => {
  const actual = await importActual<typeof import("@goat/client-runtime/state/runtime")>();
  const { Atom } = await import("effect/reactivity");
  return {
    ...actual,
    createEnvironmentRpcCommand: (_: unknown, definition: { label: string }) => ({
      label: definition.label,
      permissionAtom: () => Atom.make(true),
    }),
  };
});
vi.mock("../../state/server", async () => {
  const { Atom } = await import("effect/reactivity");
  return {
    serverEnvironment: {
      providersValueAtom: Atom.family(() => Atom.make([])),
      configValueAtom: Atom.family(() => Atom.make(undefined)),
    },
  };
});
vi.mock("../../hooks/useSettings", () => ({ useClientSettings: () => "locale" }));

it("clears a recovered read error and keeps an unsuccessful post visible across polls", async () => {
  read
    .mockReset()
    .mockResolvedValueOnce({ _tag: "Failure", cause: Cause.fail("offline") })
    .mockResolvedValue({
      _tag: "Success",
      value: {
        enabled: true,
        limit: 2,
        providers: [],
        members: [],
        deliveries: [],
        messages: [{ seq: 1, author: null, text: "First message" }],
      },
    });
  change.mockReset().mockResolvedValue({ _tag: "Failure", cause: Cause.fail("post failed") });
  using _clock = fakeTimers();
  await using screen = await render(
    <RoomPanel environmentId={EnvironmentId.make("env")} projectId={ProjectId.make("project")} />,
  );
  expect(screen.getByRole("alert").element().textContent).toContain("offline");
  await act(() => vi.advanceTimersByTimeAsync(3000));
  expect(screen.getByText("First message").elements()).toHaveLength(1);
  expect(screen.getByRole("alert").elements()).toHaveLength(0);
  await screen.getByRole("textbox").fill("Try posting");
  await screen.getByRole("button", { name: "Post", exact: true }).click();
  await act(() => vi.advanceTimersByTimeAsync(3000));
  expect(screen.getByRole("alert").element().textContent).toContain("post failed");
  expect((screen.getByRole("textbox").element() as HTMLTextAreaElement).value).toBe("Try posting");
});
