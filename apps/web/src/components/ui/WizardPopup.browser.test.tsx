import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import "../../app.css";
import "../../index.css";
import "../../lift-entry.css";
import { BoardHandoffDetail } from "../../slot-features/bot-inspector/BoardHandoffDetail.tsx";
import { MemoryForgetDialog } from "../../settings/memory/MemoryForgetDialog.tsx";
import { Dialog } from "./dialog";
import { WizardFooter, WizardHeader, WizardPanel, WizardPopup } from "./wizard";

vi.mock("gt-react", () => ({ useGT: () => (value: string) => value }));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
let dispose: () => void;
afterEach(() => dispose?.());

async function mount(node: ReactNode, height: number) {
  await page.viewport(1024, height);
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  dispose = () => { act(() => root.unmount()); host.remove(); };
  await act(async () => root.render(node));
  const dialog = document.querySelector<HTMLElement>("[role=dialog]")!;
  await Promise.all(dialog.getAnimations().map((animation) => animation.finished));
  return dialog;
}

function checkScroll(content: HTMLElement, action: HTMLElement) {
  let body: HTMLElement | null = content;
  while (body && !/auto|scroll/.test(getComputedStyle(body).overflowY)) body = body.parentElement;
  expect(body).toBeTruthy();
  const scroller = body!;
  expect(scroller.scrollHeight).toBeGreaterThan(scroller.clientHeight);
  const top = action.getBoundingClientRect().top;
  for (const offset of [0, scroller.scrollHeight]) {
    scroller.scrollTop = offset;
    const rect = action.getBoundingClientRect();
    expect(rect.top).toBe(top);
    expect(rect.bottom).toBeLessThanOrEqual(window.innerHeight);
    expect(action.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2))).toBe(true);
  }
  expect(scroller.scrollTop).toBeGreaterThan(0);
  expect(content.getBoundingClientRect().bottom).toBeLessThanOrEqual(scroller.getBoundingClientRect().bottom + 1);
}

for (const height of [672, 720]) {
  it(`keeps wizard actions visible throughout a long step at ${height}`, async () => {
    const next = vi.fn();
    const dialog = await mount(<Dialog open><WizardPopup>
      <WizardHeader title="Set up workspace" description="Select the folders to include." />
      <WizardPanel>{Array.from({ length: 40 }, (_, i) => <p key={i}>Project folder {i + 1}</p>)}</WizardPanel>
      <WizardFooter><button type="button">Cancel</button><button type="button" onClick={next}>Continue</button></WizardFooter>
    </WizardPopup></Dialog>, height);
    checkScroll(dialog.querySelector("[data-slot=dialog-panel] p:last-child")!, dialog.querySelector("[data-slot=dialog-footer] button:last-child")!);
    await page.getByText("Continue").click();
    expect(next).toHaveBeenCalledOnce();
  });

  it(`keeps the forget action in view while reading a long note at ${height}`, async () => {
    const confirm = vi.fn();
    const target = { kind: "sentence" as const, path: "Notes.md", sentence: "Keep project notes together. ".repeat(100) };
    const dialog = await mount(<MemoryForgetDialog target={target} hasGitDir busy={false} error={null}
      onCancel={vi.fn()} onConfirm={confirm} />, height);
    const button = dialog.querySelector<HTMLButtonElement>("[data-memory-forget-confirm]")!;
    checkScroll(dialog.querySelector("p:last-of-type")!, button);
    await page.getByRole("button", { name: button.textContent!, exact: true }).click();
    expect(confirm).toHaveBeenCalledWith(target);
  });

  it(`keeps handoff close available while reading the last report at ${height}`, async () => {
    const close = vi.fn();
    const report = { seq: 4, kind: "report", text: "Review completed.\n".repeat(80),
      author: { kind: "member", memberId: "m" }, provenance: { kind: "trusted" } };
    const boardAction = async ({ action }: { action: string }) => ({ ok: true, value: {
      boardAction: { action, result: action === "members" ? { members: [] } : { events: [report] } },
    } });
    const dialog = await mount(<BoardHandoffDetail client={{ boardAction } as never}
      boardId="board" memberId="m" onClose={close} />, height);
    checkScroll(dialog.querySelector("[data-board-handoff-report] p")!, dialog.querySelector("button")!);
    await page.getByRole("button").click();
    expect(close).toHaveBeenCalledOnce();
  });
}
