// Settings, Display, Panel animation speed: a docked right panel slides open at the chosen speed. It stands still when the
// speed is off, when the person asked for less motion, and when they only came to a chat whose panel was open already.
import "./app.css";
import "./index.css";
import "./lift-entry.css";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts/settings";
import type { ReactNode } from "react";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { page } from "vitest/browser";
import { SplitThreadLayout } from "./bot-home/SplitThreadLayout.tsx";
import { PreviewPanelShell } from "./components/preview/PreviewPanelShell.tsx";
import { __setClientSettingsForTests } from "./hooks/useSettings.ts";
import { V1I18n } from "./i18n.tsx";
import { ThreadFrame } from "./threads/ThreadFrame.tsx";

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  document.documentElement.removeAttribute("data-reduced-motion");
});

const frames = async (count: number) => {
  for (let index = 0; index < count; index++) await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
};

type Row = (chat: string, panel: ReactNode) => ReactNode;
const ROWS: ReadonlyArray<readonly [string, Row]> = [
  ["a thread", (chat, panel) => (
    <ThreadFrame rail={null} main={null} header={null} lights={null} sidebar={null} toggle={null} stamp={null} bottom={{}} panel={{}} sidebarWidth={0}
      navigationKey={chat} panelInline rightPanel={panel} />
  )],
  ["a bot chat", (chat, panel) => (
    <SplitThreadLayout navigationKey={chat} split={false} onClose={() => {}} chat={<div style={{ flex: 1 }} />} panel={panel} />
  )],
];

async function mount(row: Row, durationMs: 0 | 200) {
  await page.viewport(1200, 700);
  const restore = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS, panelAnimationDurationMs: durationMs });
  const host = document.createElement("div");
  host.setAttribute("data-v1", "");
  host.style.cssText = "position:relative;display:flex;width:1200px;height:700px";
  document.body.append(host);
  const root = createRoot(host);
  cleanups.push(() => { root.unmount(); restore[Symbol.dispose](); host.remove(); });
  const show = (chat: string, open: boolean) => flushSync(() => root.render(
    <V1I18n>{row(chat, open ? <PreviewPanelShell mode="inline" open defaultWidth={400}>{null}</PreviewPanelShell> : null)}</V1I18n>,
  ));
  const slides = () => (host.querySelector('[data-preview-panel-mode="inline"]')?.getAnimations() ?? [])
    .filter((animation) => animation instanceof CSSTransition && animation.transitionProperty === "width")
    .map((animation) => animation.effect?.getComputedTiming().duration);
  show("one", false);
  await frames(4);
  return { show, slides };
}

describe.each(ROWS)("the docked right panel of %s", (_name, row) => {
  it("slides open at the chosen speed", async () => {
    const { show, slides } = await mount(row, 200);
    show("one", true);
    expect(slides()).toEqual([200]);
  });

  it("stands still when the speed is off", async () => {
    const { show, slides } = await mount(row, 0);
    show("one", true);
    expect(slides()).toEqual([]);
  });

  it("stands still with the app's own Reduce motion switch, and moves again without it", async () => {
    document.documentElement.setAttribute("data-reduced-motion", "true");
    const { show, slides } = await mount(row, 200);
    show("one", true);
    expect(slides()).toEqual([]);
    show("one", false);
    document.documentElement.removeAttribute("data-reduced-motion");
    await frames(4);
    show("one", true);
    expect(slides()).toEqual([200]);
  });

  it("stands still when the person comes to a chat whose panel is open", async () => {
    const { show, slides } = await mount(row, 200);
    show("two", true);
    expect(slides()).toEqual([]);
    await frames(4);
    expect(slides()).toEqual([]);
  });
});
