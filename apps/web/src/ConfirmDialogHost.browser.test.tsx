import "./app.css";
import "./index.css";
import "./lift-entry.css";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { ConfirmDialogHost } from "./ConfirmDialogHost.tsx";
import { requestConfirmDialog, resetConfirmDialogForTests } from "./confirmDialog.ts";
import { threadConfirmationPrompt } from "./threads/threadConfirmations.ts";

let cleanup = () => {};
afterEach(() => { cleanup(); resetConfirmDialogForTests(); });

const buttons = () => [...document.querySelectorAll('[role="alertdialog"] button')].map((button) => button.textContent);

it("the button of a thread's delete dialog says Delete, any other says Confirm", async () => {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  cleanup = () => { root.unmount(); host.remove(); };
  root.render(<ConfirmDialogHost />);
  const { message, ...options } = threadConfirmationPrompt("delete", "Auth fix");
  const answer = await vi.waitFor(() => {
    const asked = requestConfirmDialog(message, options);
    expect(asked).toBeDefined();
    return { asked: asked! };
  });
  await vi.waitFor(() => expect(buttons()).toEqual(["Cancel", "Delete"]));
  (document.querySelector('[role="alertdialog"] button:last-of-type') as HTMLButtonElement).click();
  await expect(answer.asked).resolves.toBe(true);
  const next = requestConfirmDialog("Close terminal?", { variant: "destructive" });
  await vi.waitFor(() => expect(buttons()).toEqual(["Cancel", "Confirm"]));
  (document.querySelector('[role="alertdialog"] button') as HTMLButtonElement).click();
  await expect(next).resolves.toBe(false);
});
