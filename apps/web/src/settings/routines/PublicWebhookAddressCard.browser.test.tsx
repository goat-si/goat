import "../../app.css";
import { useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import type { HostSettingsUpdatePatch, ScopedHostSettingsSaveOutcome } from "../scopedHostSettings.ts";
import { PublicWebhookAddressForm } from "./PublicWebhookAddressCard.tsx";

let root: Root | undefined;
let mount: HTMLElement | undefined;
afterEach(() => {
  root?.unmount();
  mount?.remove();
  root = undefined;
  mount = undefined;
});

type Save = (patch: HostSettingsUpdatePatch) => Promise<ScopedHostSettingsSaveOutcome>;

function show(savePatch: Save, initial = "", status: "loading" | "live" | "unavailable" = "live") {
  function Harness() {
    const [saved, setSaved] = useState(initial);
    return (
      <PublicWebhookAddressForm
        saved={saved}
        status={status}
        unavailableReason={null}
        savePatch={savePatch}
        onSaved={setSaved}
      />
    );
  }
  mount = document.createElement("div");
  document.body.append(mount);
  root = createRoot(mount);
  root.render(<Harness />);
}

const input = () => page.getByLabelText("Address", { exact: true });
const button = (name: string) => page.getByRole("button", { name, exact: true });

it("previews, saves and clears the address", async () => {
  let answer: ((outcome: ScopedHostSettingsSaveOutcome) => void) | undefined;
  const save = vi.fn<Save>(() => new Promise((resolve) => { answer = resolve; }));
  show(save);
  await expect.element(page.getByText("No public address.", { exact: false })).toBeVisible();
  await expect.element(button("Save")).toBeDisabled();
  await expect.element(button("Clear")).not.toBeInTheDocument();

  await input().fill("https://hooks.example.com");
  await expect.element(page.getByText("https://hooks.example.com/v1/hooks/<id>")).toBeVisible();
  await button("Save").click();
  expect(save).toHaveBeenLastCalledWith({ publicWebhookBaseUrl: "https://hooks.example.com" });
  await expect.element(button("Saving…")).toBeDisabled();
  await expect.element(input()).toBeDisabled();
  answer?.({ ok: true });
  await expect.element(page.getByRole("status")).toHaveTextContent("Address saved.");

  await button("Clear").click();
  expect(save).toHaveBeenLastCalledWith({ publicWebhookBaseUrl: "" });
  answer?.({ ok: true });
  await expect.element(page.getByRole("status")).toHaveTextContent("Address cleared.");
  await expect.element(input()).toHaveValue("");
  await expect.element(button("Clear")).not.toBeInTheDocument();
});

it("explains a bad address and keeps what was typed, without asking the host", async () => {
  const save = vi.fn<Save>();
  show(save);
  await input().fill("http://hooks.example.com/");
  await button("Save").click();
  await expect.element(page.getByRole("alert")).toHaveTextContent(
    "Enter an https:// address without a sign-in, query or slash at the end.",
  );
  await expect.element(input()).toHaveValue("http://hooks.example.com/");
  await expect.element(input()).toHaveAttribute("aria-invalid", "true");
  expect(save).not.toHaveBeenCalled();
  await input().fill("https://hooks.example.com");
  await expect.element(page.getByRole("alert")).not.toBeInTheDocument();
});

it("keeps the entry when the host refuses the save", async () => {
  show(vi.fn<Save>(async () => ({ ok: false, error: "" })), "https://old.example.com");
  await input().fill("https://new.example.com");
  await button("Save").click();
  await expect.element(page.getByRole("alert")).toHaveTextContent("Could not save the address. Try again.");
  await expect.element(input()).toHaveValue("https://new.example.com");
  await input().fill("not an address");
  await expect.element(page.getByText("https://old.example.com/v1/hooks/<id>")).toBeVisible();
  await expect.element(button("Save")).toBeEnabled();
});

it("can not be edited while the settings are loading or out of reach", async () => {
  show(vi.fn<Save>(), "", "loading");
  await expect.element(input()).toBeDisabled();
  await expect.element(page.getByText("Loading this machine's settings…")).toBeVisible();
});
