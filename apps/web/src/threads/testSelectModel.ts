import { act } from "react";

/** Select from the currently displayed machine's provider catalog. */
export function selectCodexModel(host: HTMLElement) {
  const trigger = host.querySelector<HTMLButtonElement>("[data-model-chip-trigger]");
  if (!trigger) throw new Error("Missing model picker trigger");
  if (trigger.getAttribute("aria-expanded") !== "true") act(() => trigger.click());
  const rail = document.querySelector<HTMLButtonElement>('[role="dialog"] button[aria-label="Codex · Personal"]');
  if (!rail) throw new Error("Missing Codex provider on current machine");
  act(() => rail.click());
  const row = [...document.querySelectorAll<HTMLButtonElement>("button[data-model-row]")]
    .find((button) => button.textContent?.includes("GPT-6.1 Sol"));
  if (!row) throw new Error("Missing GPT-6.1 Sol model on current machine");
  if (row.disabled) throw new Error("GPT-6.1 Sol model is disabled");
  act(() => row.click());
}
