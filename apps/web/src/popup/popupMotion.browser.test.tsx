// How overlays open and close (DESIGN.md 8.2): one duration and curve, motion that starts at the opener, focus back at once
// on close, and nothing that scales under the system's reduced motion.
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import "./popupPolish.css";
import { act, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it } from "vitest";
import { cdp, userEvent } from "vitest/browser";
import { AlertDialog, AlertDialogPopup, AlertDialogTitle } from "../components/ui/alert-dialog.tsx";
import { Dialog, DialogPopup, DialogTitle } from "../components/ui/dialog.tsx";
import { Popover, PopoverPopup, PopoverTrigger } from "../components/ui/popover.tsx";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip.tsx";
import { CommandDialog, CommandDialogPopup } from "../palette/CommandDialog.tsx";
import { V1I18n } from "../i18n.tsx";
import { AnchoredPopup } from "./AnchoredPopup.tsx";

const cleanups: Array<() => void> = [];
const media = (value: "reduce" | "no-preference") =>
  (cdp() as unknown as { send(method: string, params: unknown): Promise<unknown> })
    .send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value }] });

beforeEach(async () => { await media("no-preference"); });
afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  await media("no-preference");
});

async function mount(node: ReactNode) {
  const host = document.createElement("div");
  host.setAttribute("data-v1", "");
  document.body.append(host);
  const root = createRoot(host);
  const render = async (next: ReactNode) => { await act(async () => root.render(<V1I18n>{next}</V1I18n>)); };
  cleanups.push(() => { act(() => root.unmount()); host.remove(); });
  await render(node);
  return render;
}

const find = async (selector: string) => {
  await expect.poll(() => document.querySelector(selector)).not.toBeNull();
  return document.querySelector<HTMLElement>(selector)!;
};
const frame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
const settled = (element: Element) => expect.poll(() => element.getAnimations().length).toBe(0);

const DIALOGS = [
  ["dialog", (open: boolean) => <Dialog open={open}><DialogPopup><DialogTitle>Rename</DialogTitle><input /></DialogPopup></Dialog>],
  ["alert-dialog", (open: boolean) => <AlertDialog open={open}><AlertDialogPopup><AlertDialogTitle>Delete</AlertDialogTitle><button type="button">No</button></AlertDialogPopup></AlertDialog>],
  ["command-dialog", (open: boolean) => <CommandDialog open={open}><CommandDialogPopup><input /></CommandDialogPopup></CommandDialog>],
] as const;

for (const [slot, dialog] of DIALOGS) {
  const selector = `[data-slot="${slot}-popup"]`;

  it(`${slot}: opens in the shared 160 ms`, async () => {
    await mount(dialog(true));
    const style = getComputedStyle(await find(selector));
    expect(style.transitionDuration.split(", ").every((value) => value === "0.16s")).toBe(true);
    expect(style.transitionTimingFunction).toContain("cubic-bezier(0.22, 1, 0.36, 1)");
  });

  it(`${slot}: gives the focus back at once on close, so the next letters are not lost`, async () => {
    const field = document.createElement("textarea");
    document.body.append(field);
    cleanups.push(() => field.remove());
    field.focus();
    const render = await mount(dialog(false));
    await render(dialog(true));
    const popup = await find(selector);
    await expect.poll(() => popup.contains(document.activeElement)).toBe(true);
    await settled(popup);
    await render(dialog(false));
    // Two frames: Base UI looks for running motion in the first one.
    await act(async () => { await frame(); await frame(); });
    expect(document.activeElement).toBe(field);
    expect(document.querySelector(selector)).toBeNull();
  });

  it(`${slot}: does not move under the system's reduced motion`, async () => {
    await media("reduce");
    await mount(dialog(true));
    expect((await find(selector)).getAnimations()).toEqual([]);
    expect(getComputedStyle(await find(selector)).transitionProperty).toBe("none");
  });
}

it("popover: gives the focus back at once on close", async () => {
  const popover = (open: boolean) => <Popover open={open}><PopoverTrigger>Organize</PopoverTrigger><PopoverPopup><button type="button">Sort</button></PopoverPopup></Popover>;
  const render = await mount(popover(false));
  (await find('[data-slot="popover-trigger"]')).focus();
  await render(popover(true));
  const popup = await find('[data-slot="popover-popup"]');
  await expect.poll(() => popup.contains(document.activeElement)).toBe(true);
  await settled(popup);
  await render(popover(false));
  await act(async () => { await frame(); await frame(); });
  expect(document.activeElement).toBe(document.querySelector('[data-slot="popover-trigger"]'));
});

/** Opens as from a shortcut and closes with Escape, as in the app. */
function Closable({ slot }: { readonly slot: "dialog" | "command-dialog" }) {
  const [open, setOpen] = useState(false);
  const inside = <input aria-label="Inside" />;
  return (
    <>
      <textarea aria-label="Message" />
      <button type="button" onClick={() => setOpen(true)}>Open</button>
      {slot === "dialog"
        ? <Dialog open={open} onOpenChange={setOpen}><DialogPopup><DialogTitle>Rename</DialogTitle>{inside}</DialogPopup></Dialog>
        : <CommandDialog open={open} onOpenChange={setOpen}><CommandDialogPopup>{inside}</CommandDialogPopup></CommandDialog>}
    </>
  );
}

for (const slot of ["dialog", "command-dialog"] as const) {
  it(`${slot}: letters typed right after Escape all reach the message`, async () => {
    await mount(<Closable slot={slot} />);
    const message = (await find('[aria-label="Message"]')) as HTMLTextAreaElement;
    message.focus();
    // A click from script leaves the focus in the message, as a shortcut does.
    await act(async () => [...document.querySelectorAll("button")].find((button) => button.textContent === "Open")!.click());
    const popup = await find(`[data-slot="${slot}-popup"]`);
    await expect.poll(() => popup.contains(document.activeElement)).toBe(true);
    await settled(popup);
    await userEvent.keyboard("{Escape}");
    // Three frames, about 50 ms: quicker than a person's next key, and far shorter than a closing fade.
    await act(async () => { await frame(); await frame(); await frame(); });
    await userEvent.keyboard("abcdefgh");
    expect(message.value).toBe("abcdefgh");
  });
}

it("tooltip: shares the overlay timing and stands still under the system's reduced motion", async () => {
  await mount(<Tooltip open><TooltipTrigger>Files</TooltipTrigger><TooltipPopup>Files</TooltipPopup></Tooltip>);
  const popup = await find('[data-slot="tooltip-popup"]');
  expect(getComputedStyle(popup).transitionDuration).toBe("0.16s");
  expect(getComputedStyle(popup).transitionTimingFunction).toContain("cubic-bezier(0.22, 1, 0.36, 1)");
  await media("reduce");
  expect(getComputedStyle(popup).transitionProperty).toBe("none");
});

for (const [side, from] of [["top", "translateY(2px)"], ["bottom", "translateY(-2px)"]] as const) {
  it(`an anchored popup on the ${side} side comes out of its opener`, async () => {
    const anchor = document.createElement("button");
    anchor.style.cssText = "position:fixed;top:300px;left:100px;height:30px";
    document.body.append(anchor);
    cleanups.push(() => anchor.remove());
    await mount(<AnchoredPopup anchor={{ current: anchor }} placement={{ side, gap: 6, align: "start" }}><div data-model-panel="" style={{ width: 100, height: 60 }} /></AnchoredPopup>);
    const [animation] = (await find("[data-model-panel]")).getAnimations();
    expect((animation!.effect as KeyframeEffect).getKeyframes()[0]).toMatchObject({ opacity: "0", transform: from });
  });
}
