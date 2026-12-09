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

it("delivers the desktop panic chords and the explicit Stop control, never bare Escape, to the production stop across card states", async () => {
  const { PreviewSessionCards } = await import("./PreviewSessionStack.tsx");
  const { useEscEmergencyStop } = await import("../cua/ComputerUseEscStopNotice.tsx");
  const { ThreadComputerUseStrip } = await import("../cua/ThreadComputerUseStrip.tsx");
  const { usePreviewSessionStack } = await import("./previewSessionStackStore.ts");
  const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
  const card = { id: "safety", threadId: "safety-thread", target: "Calendar", thread: "Thread", status: "working" as const, kind: "desktop" as const };
  let stops = 0;
  function View({ hidden, height, cards }: { hidden: boolean; height: number; cards: boolean }) {
    useEscEmergencyStop({ active: true, capture: true, onEmergencyStop: (source) => { if (source === "keyboard") stops++; } });
    return <><ThreadComputerUseStrip emergencyStopped={false} cursorPhase="acting" cursorTargetId="native-app" onStopComputerUse={() => { stops++; }} onResumeComputerUse={() => {}} /><div data-agent-screen-stack-position hidden={hidden} style={{ height, overflow: "hidden" }}><PreviewSessionCards threadId="safety-thread" cards={cards ? [card] : []} desktopActive stopped={false} onStop={() => { stops++; }} onTakeOver={() => {}} onResume={() => {}} /></div></>;
  }
  const render = async (hidden: boolean, height: number, cards = true) => { await act(async () => root.render(<View hidden={hidden} height={height} cards={cards} />)); };
  const click = async (label: string) => { await act(async () => host.querySelector<HTMLButtonElement>(`[aria-label="${label}"]`)!.click()); };
  // #4688: bare Escape is never an emergency stop; Cmd/Ctrl+Shift+Escape and Cmd/Ctrl+. are.
  const bareEscapeIgnored = async () => { const before = stops; await userEvent.keyboard("{Escape}"); await act(async () => {}); expect(stops).toBe(before); };
  const chord = async (keys: string) => { const before = stops; await userEvent.keyboard(keys); await expect.poll(() => stops).toBe(before + 1); };
  const escape = async () => {
    await bareEscapeIgnored();
    await chord("{Control>}{Shift>}{Escape}{/Shift}{/Control}");
    await chord("{Control>}.{/Control}");
  };
  // The visible desktop card's Stop button is the explicit Stop control (the strip shows only a Stop hint).
  const stopControl = async () => { const before = stops; await act(async () => host.querySelector<HTMLButtonElement>('article [aria-label="Stop"]')!.click()); expect(stops).toBe(before + 1); };
  try {
    usePreviewSessionStack.setState({ shown: {}, hidden: {}, expanded: {} });
    await render(false, 500); await click("Pin"); expect(host.querySelector('[aria-label="Unpin"]')).not.toBeNull(); await escape(); await stopControl();
    await click("Expand"); expect(host.querySelector('[aria-label="Collapse"]')).not.toBeNull(); host.querySelector<HTMLButtonElement>('[aria-label="Collapse"]')!.focus(); await escape(); await stopControl();
    await click("Expand"); await render(true, 500); expect(host.querySelector<HTMLElement>("[data-agent-screen-stack-position]")!.hidden).toBe(true); document.body.focus(); await escape();
    await render(false, 0); expect(host.querySelector<HTMLElement>("[data-agent-screen-stack-position]")!.getBoundingClientRect().height).toBe(0); document.body.focus(); await escape();
    await render(false, 500); await click("Close"); expect(host.querySelector("article")).toBeNull(); document.body.focus(); await escape();
    await render(true, 500); await escape();
  } finally { await act(async () => root.unmount()); host.remove(); usePreviewSessionStack.setState({ shown: {}, hidden: {}, expanded: {} }); }
});

it("UI-P2: auto-dismisses unpinned stopped desktop cards 1.5s after windowGone while preserving pinned cards with App closed in Chromium", async () => {
  await import("../../../../app.css");
  await import("../../../index.css");
  await import("../../v1-entry.css");
  const { PreviewSessionCards } = await import("./PreviewSessionStack.tsx");
  const { usePreviewSessionStack } = await import("./previewSessionStackStore.ts");
  const { HostClient } = await import("../../../../host/client.ts");
  const { demoWorld } = await import("../../../../host/demoWorld.ts");
  const { FakeHost } = await import("../../../../host/fakeHost.ts");
  const { memoryStorage } = await import("../../../../host/outbox.ts");
  const { HostProvider } = await import("../../../../host/HostProvider.tsx");
  const { V1Boundary } = await import("../../V1Boundary");
  await page.viewport(720, 480);
  const hadDark = document.documentElement.classList.contains("dark");
  const prevTheme = document.documentElement.getAttribute("data-theme");
  document.documentElement.classList.add("dark");
  document.documentElement.setAttribute("data-theme", "dark");
  const fake = new FakeHost(demoWorld(), { connect: "never", runStepMs: 5 });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  fake.reconnect();
  const host = document.createElement("div");
  host.style.padding = "24px";
  host.style.background = "#0b0b0c";
  host.style.width = "420px";
  host.style.minHeight = "340px";
  document.body.append(host);
  const root = createRoot(host);
  const calcCard = {
    id: "uip2-calc",
    threadId: "t-uip2",
    runId: "run-uip2",
    target: "Calculator",
    bundleId: "com.apple.calculator",
    thread: "Math check",
    status: "stopped" as const,
    keepLive: true,
    kind: "desktop" as const,
  };
  const notesCard = {
    id: "uip2-notes",
    threadId: "t-uip2",
    runId: "run-uip2",
    target: "TextEdit",
    bundleId: "com.apple.TextEdit",
    thread: "Draft notes",
    status: "stopped" as const,
    keepLive: true,
    kind: "desktop" as const,
  };
  const canvas = document.createElement("canvas");
  canvas.width = 320;
  canvas.height = 200;
  const ctx2d = canvas.getContext("2d");
  if (ctx2d) {
    ctx2d.fillStyle = "#18181b";
    ctx2d.fillRect(0, 0, 320, 200);
    ctx2d.fillStyle = "#27272a";
    ctx2d.fillRect(0, 0, 320, 28);
    ctx2d.fillStyle = "#f4f4f5";
    ctx2d.font = "14px sans-serif";
    ctx2d.fillText("TextEdit - Untitled", 16, 19);
    ctx2d.fillStyle = "#a1a1aa";
    ctx2d.font = "13px monospace";
    ctx2d.fillText("Hello from GOAT 2 UI-P2", 16, 68);
  }
  const jpegBase64 = canvas.toDataURL("image/jpeg", 0.85).split(",")[1] ?? "";
  try {
    usePreviewSessionStack.setState({ shown: {}, hidden: {}, expanded: {}, pinned: {} });
    await act(async () => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null } as never}>
          <V1Boundary style={{ display: "contents" }}>
            <PreviewSessionCards
              threadId="t-uip2"
              cards={[calcCard, notesCard]}
              stopped={false}
              onStop={() => {}}
              onTakeOver={() => {}}
              onResume={() => {}}
            />
          </V1Boundary>
        </HostProvider>,
      );
    });
    // Pin TextEdit card
    const pinButtons = host.querySelectorAll<HTMLButtonElement>('[aria-label="Pin"]');
    expect(pinButtons).toHaveLength(2);
    await act(async () => pinButtons[1]!.click());

    // Emit live frame for both, then windowGone
    await act(async () => {
      fake.emitPreviewFrame("t-uip2", {
        type: "frame",
        seq: 1,
        width: 320,
        height: 200,
        mime: "image/jpeg",
        data: jpegBase64,
        capturedAt: Date.now(),
      });
    });
    await expect.poll(() => host.querySelectorAll('img[data-live-frame="true"]').length).toBe(2);

    await act(async () => {
      fake.emitPreviewFrame("t-uip2", { type: "unavailable", reason: "windowGone" });
    });
    await expect.poll(() => host.querySelectorAll('[data-auto-dismissing="true"]').length).toBe(1);
    await expect.poll(() => host.textContent?.includes("App closed")).toBe(true);

    // Wait >1.5s: unpinned Calculator auto-dismisses; pinned TextEdit remains with "App closed" badge
    await expect.poll(() => host.querySelectorAll("article").length, { timeout: 3_500 }).toBe(1);
    expect(host.textContent).toContain("TextEdit");
    expect(host.textContent).toContain("App closed");
    expect(host.textContent).not.toContain("Calculator");
    await page.screenshot({ element: host, path: "../../../../../../.vitest/ui-p2-pinned-app-closed.png" });
  } finally {
    await act(async () => root.unmount());
    client.close();
    host.remove();
    if (!hadDark) document.documentElement.classList.remove("dark");
    if (prevTheme === null) document.documentElement.removeAttribute("data-theme");
    else document.documentElement.setAttribute("data-theme", prevTheme);
    usePreviewSessionStack.setState({ shown: {}, hidden: {}, expanded: {}, pinned: {} });
  }
});
