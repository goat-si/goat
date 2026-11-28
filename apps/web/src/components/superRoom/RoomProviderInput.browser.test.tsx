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
  await userEvent.keyboard("{Home}@wor{Enter}");
  await expect.element(input).toHaveValue("@Work account review only");
});

it("replaces the whole previous multiword mention from inside its name", async () => {
  await using screen = await render(<Composer />);
  const input = screen.getByRole("textbox", { name: "Room message" });
  await userEvent.type(input, "@Work account review");
  await userEvent.keyboard("{Home}{ArrowRight}{ArrowRight}{ArrowRight}{ArrowRight}{Enter}");
  await expect.element(input).toHaveValue("@Work account review");
});
