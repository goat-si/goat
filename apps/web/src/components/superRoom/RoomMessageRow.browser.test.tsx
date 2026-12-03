import { ProviderDriverKind, type RoomMessage } from "@goat/contracts";
import { page, userEvent } from "vite-plus/test/browser";
import { expect, it } from "vite-plus/test";
import { render } from "../../../test/render";
import { AccountAvatarContext } from "../../cloud/accountAvatar";
import { RoomMessageRow } from "./RoomMessageRow";

const iso = "2026-01-02T03:04:05Z";
const clock = new Intl.DateTimeFormat("en-GB", { timeStyle: "medium", timeZone: "UTC" });

it("keeps own bubbles compact and identifies replies from online and offline members", async () => {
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
  await userEvent.hover(li);
  await expect.element(page.getByRole("tooltip")).toHaveTextContent("03:04:05");
  expect(li.element().querySelector("strong")).toBeNull();
  const time = li.element().querySelector("time")!;
  expect(time.dateTime).toBe(iso);
  expect(time.textContent).toBe("03:04:05");
  const photo = "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==";
  await screen.rerender(
    <AccountAvatarContext.Provider value={photo}>
      {row(message, "You")}
    </AccountAvatarContext.Provider>,
  );
  expect(li.element().querySelector("img")?.src).toBe(photo);
  li.element().querySelector("img")!.dispatchEvent(new Event("error"));
  await expect.poll(() => li.element().querySelector("svg") !== null).toBe(true);
  await screen.rerender(row({ ...message, author: "codex" }, "Codex", "codex"));
  expect(li.element().querySelector('[role="img"][aria-label="Codex"] svg')).not.toBeNull();
  await screen.rerender(row({ ...message, author: "minimax" }, "MiniMax Code"));
  await expect.element(screen.getByText("MC", { exact: true })).toBeVisible();
  const legacy = { seq: 1, author: null, text: "Hello", activityAt: iso };
  await screen.rerender(row(legacy, "You"));
  expect(li.element().querySelector("time")?.textContent).toBe("Dispatched at 03:04:05");
  await screen.rerender(row({ ...legacy, author: "agent" }, "Agent"));
  await expect.element(screen.getByText("Completed at 03:04:05")).toBeVisible();
  await screen.rerender(row({ ...legacy, activityAt: null }, "You"));
  expect(li.element().textContent).toContain("Time unavailable");
  expect(li.element().querySelector("time")).toBeNull();
});
