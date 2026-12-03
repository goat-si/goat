import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { page } from "vitest/browser";
import { PreviewSessionStackSurface } from "./PreviewSessionStackSurface.tsx";

it("places the stack at the right inset below details and scrolls tall cards without moving the composer", async () => {
  await page.viewport(1530, 900);
  const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
  const view = (count: number, details: boolean) => <div data-chat-column style={{ width: 1530, height: 650, position: "relative", "--chat-content-max-width": "700px" } as React.CSSProperties}><header data-chat-header style={{ height: 40, display: "flex", justifyContent: "flex-end", paddingRight: 120 }}><button data-agent-screen-toggle>Agents</button></header>{details && <div data-thread-details-card style={{ position: "absolute", right: 12, top: 52, width: 240, height: 200 }}>Details</div>}<div data-timeline style={{ height: 100 }}>Timeline</div><div data-composer>Composer</div><PreviewSessionStackSurface anchorKey={`${count}-${details}`}><aside data-stack-scroll style={{ pointerEvents: "auto", overflowY: "auto", minHeight: 0, display: "flex", flexDirection: "column", gap: 8 }}>{Array.from({ length: count }, (_, i) => <article key={i} style={{ flexShrink: 0, width: 240, height: 500 }}>Card {i + 1}</article>)}</aside></PreviewSessionStackSurface></div>;
  try {
    await act(async () => root.render(view(1, true)));
    const column = () => host.querySelector<HTMLElement>("[data-chat-column]")!;
    const stack = () => host.querySelector<HTMLElement>("[data-agent-screen-stack-position]")!;
    const scroll = () => host.querySelector<HTMLElement>("[data-stack-scroll]")!;
    const composerTop = host.querySelector<HTMLElement>("[data-composer]")!.getBoundingClientRect().top;
    expect(Math.abs(stack().getBoundingClientRect().right - (column().getBoundingClientRect().right - 12))).toBeLessThanOrEqual(1);
    expect(stack().getBoundingClientRect().top).toBeGreaterThanOrEqual(host.querySelector<HTMLElement>("[data-thread-details-card]")!.getBoundingClientRect().bottom);
    expect(scroll().getBoundingClientRect().height).toBe(500);
    await page.screenshot({ path: "../../../../../../.vitest/agents-placement-after.png" });
    await act(async () => root.render(view(2, true)));
    expect(stack().getBoundingClientRect().bottom).toBeLessThanOrEqual(window.innerHeight - 11);
    expect(scroll().scrollHeight).toBeGreaterThan(scroll().clientHeight);
    scroll().scrollTop = scroll().scrollHeight;
    expect(scroll().scrollTop + scroll().clientHeight).toBeGreaterThanOrEqual(scroll().scrollHeight - 1);
    expect(host.querySelector<HTMLElement>("[data-composer]")!.getBoundingClientRect().top).toBe(composerTop);
  } finally { await act(async () => root.unmount()); host.remove(); }
});
