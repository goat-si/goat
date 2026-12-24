// One moving face on a screen with a dialog, a picker or the welcome flow, counted on every frame with the real stage and
// engine (docs/MOTION.md section 2.3).
import { createRoot, type Root } from "react-dom/client";
import { flushSync } from "react-dom";
import type { ReactNode } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import "../app.css";
import "../index.css";
import { BotFacePicker } from "../bot-home/BotFacePicker.tsx";
import { NewBotDialog } from "../bot-home/NewBot.tsx";
import { Dialog, DialogPopup } from "../components/ui/dialog.tsx";
import { Sheet, SheetPopup } from "../components/ui/sheet.tsx";
import { demoWorld } from "../host/demoWorld.ts";
import { HostClient } from "../host/client.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { V1I18n } from "../i18n.tsx";
import { WelcomeShell } from "../onboarding/WelcomeShell.tsx";
import { BotFaceDrawing } from "./BotFaceV1.tsx";
import { playFace } from "./faceStage.ts";

let host: HTMLElement;
let root: Root;
let client: HostClient;
beforeEach(() => {
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "integration" });
});
afterEach(() => {
  root.unmount();
  host.remove();
  client.close();
  vi.restoreAllMocks();
});

/** What a bot chat shows: a hero in its header and a bot that works in the list. */
const page = (
  <>
    <span data-at="header"><BotFaceDrawing shape="goat" color="zinc" main size={140} place="header" state="idle" seed="hero" /></span>
    <span data-at="row"><BotFaceDrawing shape="cat" color="ember" main={false} size={40} place="list" state="working" since={1} seed="row" /></span>
  </>
);
const show = (over: ReactNode = null) =>
  flushSync(() => root.render(<HostProvider value={{ client, desktop: false, build: null, now: () => new Date() }}><V1I18n>{page}{over}</V1I18n></HostProvider>));
const PLACES = "[data-at], [data-face-panel], .welcome-shell, [data-new-bot]";
/** Where each moving face is. */
const moving = () =>
  [...document.querySelectorAll("[data-face-live]")].map((face) => {
    const place = face.closest<HTMLElement>(PLACES);
    return place?.dataset.at ?? (place?.matches("[data-face-panel]") ? "preview" : place?.matches(".welcome-shell") ? "guide" : "new bot");
  });
const only = (place: string) => vi.waitFor(() => expect(moving()).toEqual([place]), { timeout: 5000 });
/** The most faces that move in one frame, over this many frames. */
async function most(frames: number): Promise<number> {
  let count = 0;
  for (let i = 0; i < frames; i++) {
    await new Promise(requestAnimationFrame);
    count = Math.max(count, moving().length);
  }
  return count;
}

// First in this file, because the engine loads once: the person touches a face that has none yet.
it("gives a dialog's face the slot when the face behind it was touched while the engine still loads", async () => {
  show();
  const header = host.querySelector('[data-at="header"] [data-bot-face]')!;
  // Later than the stage's own observer, in the same frame.
  await new Promise<void>((seen) => new IntersectionObserver((entries) => entries.some((entry) => entry.isIntersecting) && seen()).observe(header));
  expect(document.querySelector("canvas"), "no engine yet").toBeNull();
  playFace(host, "nod");
  show(<NewBotDialog onClose={() => {}} onCreated={() => {}} />);
  const opened = performance.now();
  await only("preview");
  expect(performance.now() - opened, "before the touch would have run out").toBeLessThan(2500);
});

it("moves only the preview while New bot is open, and the page's face again after it", async () => {
  show();
  await only("row");
  show(<NewBotDialog onClose={() => {}} onCreated={() => {}} />);
  expect(document.querySelectorAll("[data-new-bot] [data-face-tier=hero]")).toHaveLength(2);
  await only("preview");
  expect(await most(60)).toBe(1);
  // Without a preview the face beside the name is the one that is left.
  flushSync(() => document.querySelector<HTMLElement>('[data-face-tab="generate"]')!.click());
  await only("new bot");
  flushSync(() => document.querySelector<HTMLElement>('[data-face-tab="face"]')!.click());
  await only("preview");
  expect(await most(30)).toBe(1);
  show();
  await only("row");
});

it("moves the preview of a face picker before the header and a working bot, also outside a dialog", async () => {
  show(<BotFacePicker face={{ shape: "cloud", color: "moss", goat: false }} isMain={false} botName="Cloud" onChange={() => {}} />);
  await only("preview");
  for (const state of ["working", "sleeping", "idle"]) {
    flushSync(() => document.querySelector<HTMLElement>(`[data-face-preview-state="${state}"]`)!.click());
    expect(await most(20), state).toBe(1);
    expect(moving(), state).toEqual(["preview"]);
  }
});

it("moves only the guide while the welcome window is open", async () => {
  show();
  await only("row");
  show(<WelcomeShell stage={2}><p>Step</p></WelcomeShell>);
  await only("guide");
  expect(await most(30)).toBe(1);
});

it("rests every face behind a dialog that shows none, and under a second one", async () => {
  show();
  await only("row");
  const dialog = (inner: ReactNode) => <Dialog open><DialogPopup><p>Rename</p>{inner}</DialogPopup></Dialog>;
  show(dialog(null));
  await vi.waitFor(() => expect(moving()).toEqual([]), { timeout: 5000 });
  playFace(host, "nod");
  expect(await most(20), "a request does not wake it").toBe(0);

  show(dialog(<span data-at="inside"><BotFaceDrawing shape="star" color="wheat" main={false} size={40} place="list" state="idle" seed="inside" /></span>));
  await only("inside");
  show(<>{dialog(<span data-at="inside"><BotFaceDrawing shape="star" color="wheat" main={false} size={40} place="list" state="idle" seed="inside" /></span>)}<div role="alertdialog" aria-modal="true" aria-label="Discard" style={{ position: "fixed" }} /></>);
  await vi.waitFor(() => expect(moving()).toEqual([]), { timeout: 5000 });
  show();
  await only("row");
});

it.each([
  ["a panel", <div key="a" role="dialog" aria-label="Details" style={{ position: "fixed" }} />],
  ["a card in a panel that calls itself modal", <div key="b" role="dialog" aria-modal="true" aria-label="Device" />],
])("keeps faces moving beside %s, which covers nothing", async (_, over) => {
  show();
  await only("row");
  show(over);
  await most(5);
  expect(moving()).toEqual(["row"]);
});

it("rests faces behind a sheet only while it is open, also when it stays on the page", async () => {
  const sheet = (open: boolean) => <Sheet open={open}><SheetPopup keepMounted><p>Panel</p></SheetPopup></Sheet>;
  show(sheet(false));
  expect(document.querySelector('[data-slot="sheet-popup"]')).not.toBeNull();
  await only("row");
  for (let i = 0; i < 2; i++) {
    show(sheet(true));
    await vi.waitFor(() => expect(moving()).toEqual([]), { timeout: 5000 });
    show(sheet(false));
    await only("row");
  }
});

it("rests faces behind a dialog of the browser's own", async () => {
  show(<dialog aria-label="Step" />);
  await only("row");
  const dialog = document.querySelector("dialog")!;
  dialog.showModal();
  await vi.waitFor(() => expect(moving()).toEqual([]), { timeout: 5000 });
  dialog.close();
  await only("row");
});
