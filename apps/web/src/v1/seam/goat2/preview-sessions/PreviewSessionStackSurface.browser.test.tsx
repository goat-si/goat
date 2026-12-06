import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { page, userEvent } from "vitest/browser";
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

it("remeasures a Details portal mounted, resized and removed after the stack", async () => {
  await page.viewport(1530, 900);
  const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
  const portal = document.createElement("div"); document.body.append(portal);
  try {
    await act(async () => root.render(<div data-chat-column style={{ width: 1500 }}><header data-chat-header style={{ height: 40 }}>Thread</header><PreviewSessionStackSurface anchorKey="stable"><aside style={{ width: 240, height: 100 }}>Card</aside></PreviewSessionStackSurface></div>));
    const stack = () => host.querySelector<HTMLElement>("[data-agent-screen-stack-position]")!;
    const initial = stack().getBoundingClientRect().top;
    const details = document.createElement("div"); details.setAttribute("data-thread-details-card", "");
    Object.assign(details.style, { position: "fixed", top: `${initial}px`, left: "1248px", width: "240px", height: "160px" });
    portal.append(details);
    await expect.poll(() => stack().getBoundingClientRect().top).toBeGreaterThanOrEqual(details.getBoundingClientRect().bottom + 11);
    details.style.height = "260px";
    await expect.poll(() => stack().getBoundingClientRect().top).toBeGreaterThanOrEqual(details.getBoundingClientRect().bottom + 11);
    details.remove();
    await expect.poll(() => stack().getBoundingClientRect().top).toBe(initial);
  } finally { await act(async () => root.unmount()); portal.remove(); host.remove(); }
});

it("delivers desktop Escape to the production stop control across card states", async () => {
  const { PreviewSessionCards } = await import("./PreviewSessionStack.tsx");
  const { useEscEmergencyStop } = await import("../cua/ComputerUseEscStopNotice.tsx");
  const { ThreadComputerUseStrip } = await import("../cua/ThreadComputerUseStrip.tsx");
  const { usePreviewSessionStack } = await import("./previewSessionStackStore.ts");
  const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
  const card = { id: "safety", threadId: "safety-thread", target: "Calendar", thread: "Thread", status: "working" as const, kind: "desktop" as const };
  let stops = 0;
  function View({ hidden, height, cards }: { hidden: boolean; height: number; cards: boolean }) {
    useEscEmergencyStop({ active: true, capture: true, onEmergencyStop: (source) => { if (source === "keyboard") stops++; } });
    return <><ThreadComputerUseStrip emergencyStopped={false} cursorPhase="acting" cursorTargetId="native-app" onStopComputerUse={() => { stops++; }} onResumeComputerUse={() => {}} /><div data-agent-screen-stack-position hidden={hidden} style={{ height, overflow: "hidden" }}><PreviewSessionCards threadId="safety-thread" cards={cards ? [card] : []} desktopActive stopped={false} onStop={() => {}} onTakeOver={() => {}} onResume={() => {}} /></div></>;
  }
  const render = async (hidden: boolean, height: number, cards = true) => { await act(async () => root.render(<View hidden={hidden} height={height} cards={cards} />)); };
  const click = async (label: string) => { await act(async () => host.querySelector<HTMLButtonElement>(`[aria-label="${label}"]`)!.click()); };
  const escape = async () => { const before = stops; await userEvent.keyboard("{Escape}"); await expect.poll(() => stops).toBe(before + 1); };
  try {
    usePreviewSessionStack.setState({ shown: {}, hidden: {}, expanded: {} });
    await render(false, 500); await click("Pin"); expect(host.querySelector('[aria-label="Unpin"]')).not.toBeNull(); await escape();
    await click("Expand"); expect(host.querySelector('[aria-label="Collapse"]')).not.toBeNull(); host.querySelector<HTMLButtonElement>('[aria-label="Collapse"]')!.focus(); await escape();
    await click("Expand"); await render(true, 500); expect(host.querySelector<HTMLElement>("[data-agent-screen-stack-position]")!.hidden).toBe(true); document.body.focus(); await escape();
    await render(false, 0); expect(host.querySelector<HTMLElement>("[data-agent-screen-stack-position]")!.getBoundingClientRect().height).toBe(0); document.body.focus(); await escape();
    await render(false, 500); await click("Close"); expect(host.querySelector("article")).toBeNull(); document.body.focus(); await escape();
    await render(true, 500); await escape();
  } finally { await act(async () => root.unmount()); host.remove(); usePreviewSessionStack.setState({ shown: {}, hidden: {}, expanded: {} }); }
});
