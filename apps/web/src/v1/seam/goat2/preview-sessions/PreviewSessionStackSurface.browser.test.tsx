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

it("keeps child state mounted when the pane narrows and widens", async () => {
  await page.viewport(1530, 900);
  const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
  document.documentElement.style.setProperty("--chat-content-max-width", "700px");
  const view = (width: number) => <div data-chat-column style={{ width, "--chat-content-max-width": "700px" } as React.CSSProperties}><header data-chat-header style={{ width, height: 40 }}>Header</header><PreviewSessionStackSurface anchorKey="pinned"><input aria-label="pinned state" defaultValue="" /></PreviewSessionStackSurface></div>;
  try {
    await act(async () => root.render(view(1400)));
    const input = host.querySelector<HTMLInputElement>('[aria-label="pinned state"]')!;
    input.value = "pinned";
    await act(async () => root.render(view(900)));
    await expect.poll(() => host.querySelector<HTMLElement>('[data-agent-screen-stack-position]')!.hidden).toBe(true);
    await act(async () => root.render(view(1400)));
    await expect.poll(() => host.querySelector<HTMLElement>('[data-agent-screen-stack-position]')!.hidden).toBe(false);
    expect(host.querySelector<HTMLInputElement>('[aria-label="pinned state"]')).toBe(input);
    expect(input.value).toBe("pinned");
  } finally { await act(async () => root.unmount()); host.remove(); }
});

it("does not intercept Escape after an expanded card is closed or clipped to zero height", async () => {
  const { PreviewSessionCards } = await import("./PreviewSessionStack.tsx");
  const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
  const card = { id: "escape", threadId: "escape-thread", target: "Calendar", thread: "Thread", status: "working" as const, kind: "desktop" as const };
  const render = (height: number) => <div data-agent-screen-stack-position style={{ height, overflow: "hidden" }}><PreviewSessionCards threadId="escape-thread" cards={[card]} stopped={false} onStop={() => {}} onTakeOver={() => {}} onResume={() => {}} /></div>;
  try {
    await act(async () => root.render(render(500)));
    await act(async () => host.querySelector<HTMLButtonElement>('[aria-label="Expand"]')!.click());
    await act(async () => root.render(render(0)));
    const clipped = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
    await act(async () => window.dispatchEvent(clipped)); expect(clipped.defaultPrevented).toBe(false);
    await act(async () => root.render(render(500)));
    await act(async () => host.querySelector<HTMLButtonElement>('[aria-label="Close"]')!.click());
    const closed = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
    await act(async () => window.dispatchEvent(closed)); expect(closed.defaultPrevented).toBe(false);
  } finally { await act(async () => root.unmount()); host.remove(); }
});

it("delivers Escape to the active emergency stop in every card state", async () => {
  const { PreviewSessionCards } = await import("./PreviewSessionStack.tsx");
  const { useEscEmergencyStop } = await import("../cua/ComputerUseEscStopNotice.tsx");
  const { usePreviewSessionStack } = await import("./previewSessionStackStore.ts");
  const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
  const card = { id: "safety", threadId: "safety-thread", target: "Calendar", thread: "Thread", status: "working" as const, kind: "desktop" as const };
  let stops = 0;
  function View({ visible, height, cards }: { visible: boolean; height: number; cards: boolean }) {
    useEscEmergencyStop({ active: true, onEmergencyStop: () => { stops++; } });
    return <div data-agent-screen-stack-position style={{ height, overflow: "hidden" }}><PreviewSessionCards stackVisible={visible} threadId="safety-thread" cards={cards ? [card] : []} stopped={false} onStop={() => {}} onTakeOver={() => {}} onResume={() => {}} /></div>;
  }
  const render = async (visible: boolean, height: number, cards = true) => { await act(async () => root.render(<View visible={visible} height={height} cards={cards} />)); };
  const click = async (label: string) => { await act(async () => host.querySelector<HTMLButtonElement>(`[aria-label="${label}"]`)!.click()); };
  const escape = async () => { const before = stops; await act(async () => window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }))); expect(stops).toBe(before + 1); };
  try {
    usePreviewSessionStack.setState({ shown: {}, hidden: {}, narrow: {}, revealed: {}, expanded: {} });
    await render(true, 500); await click("Pin"); await escape();
    await click("Expand"); await escape();
    await click("Expand"); await render(false, 500); await escape();
    await render(true, 0); await escape();
    await render(true, 500); await click("Close"); await escape();
    usePreviewSessionStack.setState({ hidden: {}, narrow: { "safety-thread": true }, revealed: {} });
    await render(false, 500); await escape();
  } finally { await act(async () => root.unmount()); host.remove(); usePreviewSessionStack.setState({ shown: {}, hidden: {}, narrow: {}, revealed: {}, expanded: {} }); }
});
