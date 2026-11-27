import { ProviderDriverKind, type RoomMessage } from "@goat/contracts";
import { expect, it } from "vite-plus/test";
import { render } from "../../../test/render";
import { RoomMessageRow } from "./RoomMessageRow";

const iso = "2026-01-02T03:04:05Z";
const clock = new Intl.DateTimeFormat("en-GB", { timeStyle: "medium", timeZone: "UTC" });

it("shows author avatars and persistent posting times, including when a member is offline", async () => {
  const row = (message: RoomMessage, name: string, driver?: string) => (
    <ol>
      <RoomMessageRow
        message={message}
        name={name}
        provider={driver ? { driverKind: ProviderDriverKind.make(driver) } : undefined}
        clock={clock}
      >
        {message.text}
      </RoomMessageRow>
    </ol>
  );
  const message = { seq: 1, author: null, postedAt: iso, text: "Hello" };
  await using screen = await render(row(message, "You"), { router: false });
  const li = screen.getByRole("listitem");
  expect(li.element().querySelector("svg")).not.toBeNull();
  const time = li.element().querySelector("time")!;
  expect(time.dateTime).toBe(iso);
  expect(time.textContent).toBe("03:04:05");
  await screen.rerender(row({ ...message, author: "codex" }, "Codex", "codex"));
  expect(li.element().querySelector('[role="img"][aria-label="Codex"] svg')).not.toBeNull();
  await screen.rerender(row({ ...message, author: "minimax" }, "MiniMax Code"));
  await expect.element(screen.getByText("MC", { exact: true })).toBeVisible();
  const legacy = { seq: 1, author: null, text: "Hello", activityAt: iso };
  await screen.rerender(row(legacy, "You"));
  await expect.element(screen.getByText("Dispatched at 03:04:05")).toBeVisible();
  await screen.rerender(row({ ...legacy, author: "agent" }, "Agent"));
  await expect.element(screen.getByText("Completed at 03:04:05")).toBeVisible();
  await screen.rerender(row({ ...legacy, activityAt: null }, "You"));
  await expect.element(screen.getByText("Time unavailable")).toBeVisible();
  expect(li.element().querySelector("time")).toBeNull();
});
