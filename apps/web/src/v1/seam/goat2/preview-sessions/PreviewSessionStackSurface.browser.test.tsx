import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { page } from "vitest/browser";
import { PreviewSessionStackSurface } from "./PreviewSessionStackSurface.tsx";

it("anchors to the header toggle when the workspace and details layout change without moving the composer", async () => {
  const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
  const view = (details: boolean) => <div data-chat-column style={{ width: details ? 600 : 900, position: "relative" }}><header style={{ display: "flex", justifyContent: "flex-end", height: 40, paddingRight: details ? 220 : 20 }}><button data-agent-screen-toggle>Agents on screen</button></header>{details && <div data-thread-details-card style={{ position: "absolute", right: 190, top: 40, width: 220, height: 100 }}>Details</div>}<div data-timeline style={{ height: 100 }}>Timeline</div><div data-composer>Composer</div><PreviewSessionStackSurface anchorKey={String(details)}><aside>Calendar</aside></PreviewSessionStackSurface></div>;
  try {
    await act(async () => root.render(view(false)));
    const toggle = () => host.querySelector<HTMLElement>("[data-agent-screen-toggle]")!;
    const stack = () => host.querySelector<HTMLElement>("[data-agent-screen-stack-position]")!;
    await page.screenshot({ path: "../../../../../../.vitest/agents-stack-after.png" });
    const composerTop = host.querySelector<HTMLElement>("[data-composer]")!.getBoundingClientRect().top;
    expect(Math.abs(stack().getBoundingClientRect().right - toggle().getBoundingClientRect().right)).toBeLessThanOrEqual(1);
    expect(stack().getBoundingClientRect().top).toBeGreaterThanOrEqual(toggle().getBoundingClientRect().bottom);
    await act(async () => root.render(view(true)));
    expect(Math.abs(stack().getBoundingClientRect().right - toggle().getBoundingClientRect().right)).toBeLessThanOrEqual(1);
    expect(stack().getBoundingClientRect().top).toBeGreaterThanOrEqual(host.querySelector<HTMLElement>("[data-thread-details-card]")!.getBoundingClientRect().bottom);
    expect(host.querySelector<HTMLElement>("[data-composer]")!.getBoundingClientRect().top).toBe(composerTop);
  } finally { await act(async () => root.unmount()); host.remove(); }
});

it("reanchors when a toggle appears, disappears and returns after a thread is already open", async () => {
  const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
  const view = (toggle: boolean) => <div data-chat-column style={{ width: 800 }}><header data-chat-header style={{ display: "flex", justifyContent: "flex-end", width: 700, height: 40 }}>{toggle && <button data-agent-screen-toggle>Agents</button>}</header><PreviewSessionStackSurface anchorKey="same-thread"><aside>Calendar</aside></PreviewSessionStackSurface></div>;
  const right = (selector: string) => host.querySelector<HTMLElement>(selector)!.getBoundingClientRect().right;
  try {
    await act(async () => root.render(view(false)));
    expect(Math.abs(right("[data-agent-screen-stack-position]") - right("[data-chat-header]"))).toBeLessThanOrEqual(1);
    await act(async () => root.render(view(true)));
    await expect.poll(() => Math.abs(right("[data-agent-screen-stack-position]") - right("[data-agent-screen-toggle]"))).toBeLessThanOrEqual(1);
    await act(async () => root.render(view(false)));
    await expect.poll(() => Math.abs(right("[data-agent-screen-stack-position]") - right("[data-chat-header]"))).toBeLessThanOrEqual(1);
    await act(async () => root.render(view(true)));
    await expect.poll(() => Math.abs(right("[data-agent-screen-stack-position]") - right("[data-agent-screen-toggle]"))).toBeLessThanOrEqual(1);
  } finally { await act(async () => root.unmount()); host.remove(); }
});
