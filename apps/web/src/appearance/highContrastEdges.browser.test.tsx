// High contrast gives an edge to what is told apart by its fill alone: quiet buttons and cards (DESIGN.md §2.3).
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import "../inbox/inbox.css";
import "../bot-home/botHome.css";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { CARD_SURFACE, STRIP_SURFACE } from "../cardSurface.ts";
import { GroupedCard } from "../components/ui/grouped-card.tsx";
import { ComputerUseApprovalDock } from "../cua/ComputerUseApprovalDock.tsx";
import { DockDeferredCap, DockSigninDrawer } from "../dock/DockQueueChrome.tsx";
import { CodeCellApprovalContext } from "../requests/CodeCellApprovalContext.tsx";

const html = document.documentElement;
let cleanup = () => {};
afterEach(() => {
  cleanup();
  html.removeAttribute("data-high-contrast");
  html.classList.remove("dark");
});

const CLEAR = "rgba(0, 0, 0, 0)";
const none = () => {};
const words = (key: string) => key;

it("draws the edge of every quiet button of a waiting request in high contrast, without changing its size", () => {
  const host = document.createElement("div");
  host.dataset.v1 = "";
  document.body.append(host);
  const root = createRoot(host);
  cleanup = () => { root.unmount(); host.remove(); };
  flushSync(() => root.render(
    <>
      <DockDeferredCap count={1} activeTypeLabel="Approval" onReview={none} t={words} />
      <DockSigninDrawer prompt="Sign in" url="https://example.com" disabled={false} isResponding={false} onAccept={none} onCancel={none} t={words} />
      <ComputerUseApprovalDock request={{ requestId: "r", category: "app", botName: "Scout", target: "Notes" }} onDecision={none} locale="en" />
      <CodeCellApprovalContext threadId="t" fetchScript={async () => "return 1;"}
        meta={{ cellId: "c", lineageId: "l", blockedStep: 1, blockedPath: "worktree.remove", completedSteps: [], scriptBlobId: "blob" }} />
    </>,
  ));
  const buttons = [...host.querySelectorAll<HTMLElement>("button, a[href]")];
  expect(buttons.length).toBeGreaterThanOrEqual(8);
  const sizes = () => buttons.map((button) => [button.offsetWidth, button.offsetHeight]);
  const before = sizes();
  html.setAttribute("data-high-contrast", "true");
  for (const button of buttons) for (const animation of button.getAnimations()) animation.finish();
  for (const button of buttons) {
    const { borderTopColor, borderTopStyle, borderTopWidth } = getComputedStyle(button);
    expect([borderTopStyle, borderTopWidth], button.textContent ?? "").toEqual(["solid", "1px"]);
    expect(borderTopColor, button.textContent ?? "").not.toBe(CLEAR);
  }
  expect(sizes()).toEqual(before);
});

for (const theme of ["light", "dark"] as const) {
  it("draws the edge of every kind of card in high contrast only, " + theme, () => {
    html.classList.toggle("dark", theme === "dark");
    const host = document.createElement("div");
    host.dataset.v1 = "";
    document.body.append(host);
    const root = createRoot(host);
    cleanup = () => { root.unmount(); host.remove(); };
    flushSync(() => root.render(
      <>
        <div data-card="" style={CARD_SURFACE} />
        <div data-card="" style={STRIP_SURFACE} />
        <GroupedCard data-card="" />
        <div data-card="" className="goat2-inbox-card" />
        <div data-card="" className="bh-group-card" />
        <div data-card="" className="bh-strip" />
        <div data-card="" className="bh-memory-card" />
      </>,
    ));
    const cards = [...host.querySelectorAll<HTMLElement>("[data-card]")];
    expect(cards).toHaveLength(7);
    for (const card of cards) expect(getComputedStyle(card).outlineStyle, card.className).toBe("none");
    html.setAttribute("data-high-contrast", "true");
    for (const card of cards) {
      const { outlineStyle, outlineWidth, outlineColor } = getComputedStyle(card);
      expect([outlineStyle, outlineWidth], card.className).toEqual(["solid", "1px"]);
      expect(outlineColor, card.className).not.toBe(CLEAR);
    }
  });
}
