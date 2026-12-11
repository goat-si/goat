// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { V1I18n } from "./i18n.tsx";
import { RenameThreadDialogHost, requestThreadRename } from "./RenameThreadDialog.tsx";

it("uses the error foreground for the empty-title alert", async () => {
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  try {
    await act(async () => root.render(<V1I18n><RenameThreadDialogHost /></V1I18n>));
    await act(async () => { void requestThreadRename(""); });
    const form = document.querySelector("[data-rename-thread-dialog] form");
    expect(form).not.toBeNull();
    await act(async () => form!.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })));
    const alert = document.querySelector('[role="alert"]');
    expect(alert?.textContent).toBeTruthy();
    expect(alert?.classList.contains("text-destructive-foreground")).toBe(true);
  } finally {
    await act(async () => root.unmount());
    container.remove();
  }
});
