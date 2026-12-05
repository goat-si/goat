import "~/index.css";
import { ProviderInstanceId } from "@goat/contracts";
import { useState } from "react";
import { expect, it } from "vite-plus/test";
import { userEvent } from "vite-plus/test/browser";
import { render } from "../../../test/render";
import { RoomProviderInput } from "./RoomProviderInput";
import { roomAddresses } from "./roomAddresses";

function Composer() {
  const [value, setValue] = useState("");
  const providers = ["codex", "codex-work"].map((id) => ({
    handle: ProviderInstanceId.make(id),
    label: id === "codex" ? "Personal" : "Work account",
    modelSelection: { instanceId: ProviderInstanceId.make(id), model: "model" },
  }));
  return (
    <RoomProviderInput
      value={value}
      onChange={setValue}
      disabled={false}
      providers={providers}
      address={roomAddresses(providers).name}
    />
  );
}

it("selects a specific account by name in the message and continues typing its instructions", async () => {
  await using screen = await render(<Composer />);
  const input = screen.getByRole("textbox", { name: "Room message" });
  await userEvent.type(input, "Please @wor");
  await expect.element(screen.getByRole("option", { name: /Work account/ })).toBeVisible();
  await userEvent.keyboard("{Enter}");
  await userEvent.keyboard("review only");
  await expect.element(input).toHaveValue("Please @Work account review only");
});

it("inserts an account before an existing instruction without erasing its first word", async () => {
  await using screen = await render(<Composer />);
  const input = screen.getByRole("textbox", { name: "Room message" });
  await userEvent.type(input, "review only");
  (input.element() as HTMLTextAreaElement).setSelectionRange(0, 0);
  await userEvent.keyboard("@wor{Enter}");
  await expect.element(input).toHaveValue("@Work account review only");
});

it("replaces the whole previous multiword mention from inside its name", async () => {
  await using screen = await render(<Composer />);
  const input = screen.getByRole("textbox", { name: "Room message" });
  await userEvent.type(input, "@Work account review");
  (input.element() as HTMLTextAreaElement).setSelectionRange(5, 5);
  await userEvent.keyboard("{ArrowLeft}");
  await expect.element(screen.getByRole("option", { name: /Work account/ })).toBeVisible();
  await userEvent.keyboard("{Enter}");
  await expect.element(input).toHaveValue("@Work account review");
});

it("floats above the composer without resizing it and shares one pointer and keyboard highlight", async () => {
  await using screen = await render(
    <form className="relative mt-64 w-[30rem] max-w-full">
      <Composer />
    </form>,
  );
  const form = screen.container.querySelector("form")!;
  const input = screen.getByRole("textbox");
  const height = form.offsetHeight;
  await userEvent.type(input, "@");
  const menu = screen.getByRole("listbox").element().getBoundingClientRect();
  expect(form.offsetHeight).toBe(height);
  expect(menu.bottom).toBeLessThanOrEqual(form.getBoundingClientRect().top);
  expect(menu.width).toBeLessThan(form.offsetWidth);
  const second = screen.getByRole("option", { name: /Work account/ });
  await second.hover();
  await expect.element(second).toHaveAttribute("aria-selected", "true");
  expect(form.querySelectorAll('[aria-selected="true"]')).toHaveLength(1);
  await userEvent.keyboard("{ArrowUp}{Enter}");
  await expect.element(input).toHaveValue("@Personal ");
  await userEvent.type(input, "@wor");
  await second.click();
  await expect.element(input).toHaveValue("@Personal @Work account ");
});
