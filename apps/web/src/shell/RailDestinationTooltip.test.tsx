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

it("marks the trigger with its rail slot and shows the Cmd+Option+N chord beside the label", async () => {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  await act(async () => root.render(
    <RailDestinationTooltip label="Inbox" slot={{ index: 2, name: "Inbox", shortcut: "⌥⌘3" }}>{(button) => <button {...button}>icon</button>}</RailDestinationTooltip>,
  ));
  const trigger = container.querySelector("button")!;
  expect(trigger.getAttribute("data-rail-slot")).toBe("2");
  expect(trigger.getAttribute("data-rail-slot-name")).toBe("Inbox");
  await act(async () => trigger.focus());
  const popup = document.querySelector('[data-slot="tooltip-popup"]');
  expect(popup?.querySelector("[data-rail-tooltip-shortcut]")?.textContent).toBe("Inbox⌥⌘3");
  expect(popup?.querySelector('[data-slot="kbd"]')?.textContent).toBe("⌥⌘3");
  await act(async () => root.unmount());
  container.remove();
});

it("keeps the plain label when the rail slot has no chord (unbound or past the ninth slot)", async () => {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  await act(async () => root.render(
    <RailDestinationTooltip label="Media" slot={{ index: 9, name: "Media", shortcut: null }}>{(button) => <button {...button}>icon</button>}</RailDestinationTooltip>,
  ));
  const trigger = container.querySelector("button")!;
  expect(trigger.getAttribute("data-rail-slot")).toBe("9");
  await act(async () => trigger.focus());
  const popup = document.querySelector('[data-slot="tooltip-popup"]');
  expect(popup?.textContent).toContain("Media");
  expect(popup?.querySelector('[data-slot="kbd"]')).toBeNull();
  await act(async () => root.unmount());
  container.remove();
});
