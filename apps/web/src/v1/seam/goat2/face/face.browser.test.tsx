// The same activity puts the GOAT bot and a member bot in the same state with the same eye keyframes (owner FACE FINAL:
// one face engine; only the head path and colour differ).
import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { expect, it } from "vitest";
import { demoWorld } from "../../../../host/demoWorld.ts";
import type { Goat2SidebarCard } from "../sidebar/cardShell.ts";
import { V1BotFaceForCards } from "./BotFaceV1.tsx";

const base = () => Object.values(demoWorld().threads)[0]!.card as unknown as Goat2SidebarCard;

async function drawn(main: boolean, card: Goat2SidebarCard | null, waitingCount: number, reading: boolean) {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  flushSync(() => root.render(<V1BotFaceForCards face={{ shape: "cloud", color: "moss" }} main={main} size={40} place="header" card={card} workers={[]} waitingCount={waitingCount} reading={reading} />));
  // The face claims the page's one motion once it is seen on screen.
  await new Promise((resolve) => setTimeout(resolve, 150));
  const face = host.querySelector<HTMLElement>("[data-bot-face]")!;
  const eyes = host.querySelector<HTMLElement>("[data-face-eyes]")!;
  const frames = eyes.getAnimations().map((a) => (a.effect as KeyframeEffect).getKeyframes().map((k) => ({ offset: k.offset, transform: k.transform })));
  const timing = eyes.getAnimations().map((a) => a.effect?.getTiming().duration);
  const out = { state: face.dataset.botFace, frames, timing, memberBody: host.innerHTML.includes("data-part=\"body\"") };
  root.unmount();
  host.remove();
  return out;
}

it("moves the GOAT bot and a member bot alike for the same activity", async () => {
  const at = new Date().toISOString();
  const running = { ...base(), status: "running", updatedAt: at } as Goat2SidebarCard;
  const cases: Array<[string, Goat2SidebarCard | null, number, boolean]> = [
    ["working", running, 0, false],
    ["reading", null, 0, true],
    // The person's message waits in the queue: v1 shows the bot reading it (goatBotRowFaceSignals).
    ["reading", { ...base(), status: "queued", updatedAt: at } as Goat2SidebarCard, 0, false],
    ["waiting", running, 1, false],
    ["idle", { ...base(), status: "idle", latestAnswerExcerpt: "", updatedAt: at } as Goat2SidebarCard, 0, false],
  ];
  for (const [expected, card, waiting, reading] of cases) {
    const goat = await drawn(true, card, waiting, reading);
    const member = await drawn(false, card, waiting, reading);
    expect(goat.state, expected).toBe(expected);
    expect(member.state, expected).toBe(expected);
    expect(member.frames, expected).toEqual(goat.frames);
    expect(member.timing, expected).toEqual(goat.timing);
    if (expected === "working" || expected === "reading") expect(goat.frames[0]!.length, expected).toBeGreaterThan(1);
    expect(goat.memberBody).toBe(false);
    expect(member.memberBody).toBe(true);
  }
});

it("keeps the moving face's eye animation running across re-renders with the same activity", async () => {
  const running = { ...base(), status: "running", updatedAt: new Date().toISOString() } as Goat2SidebarCard;
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  // A card frame re-renders the face with new objects carrying the same activity.
  const draw = (main: boolean) => flushSync(() => root.render(<V1BotFaceForCards face={{ shape: "cloud", color: "moss" }} main={main} size={40} place="header" card={{ ...running }} workers={[]} waitingCount={0} />));
  for (const main of [true, false]) {
    draw(main);
    await new Promise((resolve) => setTimeout(resolve, 150));
    const eyes = () => host.querySelector<HTMLElement>("[data-face-eyes]")!;
    const [first] = eyes().getAnimations();
    expect(first, String(main)).toBeDefined();
    for (let i = 0; i < 3; i++) draw(main);
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(eyes().getAnimations(), String(main)).toEqual([first]);
    expect(first!.playState, String(main)).toBe("running");
  }
  root.unmount();
  host.remove();
});

