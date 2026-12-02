// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { RailDestinationTooltip } from "./RailDestinationTooltip.tsx";

it("shows the label on focus in the v1 portal and preserves the trigger", async () => {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const click = vi.fn();
  await act(async () => root.render(<RailDestinationTooltip label="Threads">{(button) => <button {...button} onClick={click}>icon</button>}</RailDestinationTooltip>));
  const trigger = container.querySelector("button")!;
  expect(trigger.hasAttribute("title")).toBe(false);
  expect(trigger.hasAttribute("data-rail-hover-target")).toBe(true);
  await act(async () => trigger.focus());
  const popup = document.querySelector('[data-slot="tooltip-popup"]');
  expect(popup?.textContent).toContain("Threads");
  expect(popup?.closest("[data-v1][data-v1-portal]")).not.toBeNull();
  expect(popup?.closest('[data-side="right"]')).not.toBeNull();
  await act(async () => trigger.click());
  expect(click).toHaveBeenCalledOnce();
  await act(async () => root.unmount());
  container.remove();
});
