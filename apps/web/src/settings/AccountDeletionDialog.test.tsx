// @vitest-environment jsdom
import "../i18n/groups/settings.ts";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { AccountDeletionDialog } from "./AccountDeletionDialog.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
afterEach(() => { act(() => root?.unmount()); root = null; document.body.innerHTML = ""; });

function open(busy = false) {
  const host = document.createElement("div");
  const trigger = document.createElement("button");
  document.body.append(trigger, host);
  trigger.focus();
  root = createRoot(host);
  const onClose = vi.fn();
  act(() => root!.render(<AccountDeletionDialog open retryMode={false} email="a@example.com" busy={busy} inFlight={false} steps={[]} onClose={onClose} onConfirmDelete={() => {}} />));
  const dialog = host.querySelector<HTMLElement>("[data-account-delete-dialog]")!;
  return { dialog, trigger, onClose };
}
const press = (target: Element, key: string, shiftKey = false) => act(() => { target.dispatchEvent(new KeyboardEvent("keydown", { key, shiftKey, bubbles: true, cancelable: true })); });

it("takes the focus on its close button and closes with Escape wherever the focus is", () => {
  const { dialog, onClose } = open();
  expect(document.activeElement).toBe(dialog.querySelector("[data-account-delete-close]"));
  // The Settings page behind it must not take the same Escape.
  const behind = vi.fn();
  document.body.addEventListener("keydown", behind);
  press(document.body, "Escape");
  document.body.removeEventListener("keydown", behind);
  expect(onClose).toHaveBeenCalledTimes(1);
  expect(behind).not.toHaveBeenCalled();
});

it("stays open while the account is being deleted", () => {
  const { onClose } = open(true);
  press(document.body, "Escape");
  expect(onClose).not.toHaveBeenCalled();
});

it("keeps Tab inside, both ways", () => {
  const { dialog, trigger } = open();
  const stops = [...dialog.querySelectorAll<HTMLElement>("button:not([disabled]), input:not([disabled])")];
  stops.at(-1)!.focus();
  press(stops.at(-1)!, "Tab");
  expect(document.activeElement).toBe(stops[0]);
  press(stops[0]!, "Tab", true);
  expect(document.activeElement).toBe(stops.at(-1));
  expect(document.activeElement).not.toBe(trigger);
});
