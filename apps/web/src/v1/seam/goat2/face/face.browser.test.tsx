// The same activity puts the GOAT bot and a member bot in the same state with the same animation engine (owner FACE FINAL:
// one face engine; only the head path and colour differ).
import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { expect, it, vi } from "vitest";
import { goatBotFaceMotion, type GoatBotFaceState } from "@goat/client-runtime/goatBot";
import { demoWorld } from "../../../../host/demoWorld.ts";
import type { Goat2SidebarCard } from "../sidebar/cardShell.ts";
import { setReducedMotion } from "../../hooks/useAppearancePrefs.ts";
import { BotFaceDrawing, V1BotFaceForCards } from "./BotFaceV1.tsx";

const base = () => Object.values(demoWorld().threads)[0]!.card as unknown as Goat2SidebarCard;

// The face claims the page's one motion once its IntersectionObserver has seen it on screen, a few tasks after the
// render. A fixed 150 ms sleep raced that beside the browser project's parallel files (no animation read yet), so a
// moving state waits for its eye animation; a still state has none to wait for.
async function settledEyes(host: HTMLElement): Promise<HTMLElement> {
  const face = host.querySelector<HTMLElement>("[data-bot-face]")!;
  if (goatBotFaceMotion(face.dataset.botFace as GoatBotFaceState) !== null) {
    await vi.waitFor(() => expect(host.querySelectorAll("svg.grokbot [data-face-eyes] > g[transform] path").length).toBeGreaterThan(0), { timeout: 5000 });
  }
  return host.querySelector<HTMLElement>("[data-face-eyes]")!;
}

async function drawn(main: boolean, card: Goat2SidebarCard | null, waitingCount: number, reading: boolean) {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  flushSync(() => root.render(<V1BotFaceForCards face={{ shape: "cloud", color: "moss" }} main={main} size={40} place="header" card={card} workers={[]} waitingCount={waitingCount} reading={reading} />));
  const eyes = await settledEyes(host);
  const face = host.querySelector<HTMLElement>("[data-bot-face]")!;
  const engineState = host.querySelector("[data-face-engine]")?.getAttribute("data-face-engine");
  const out = { state: face.dataset.botFace, engineState, eyes: eyes.children.length, memberBody: host.innerHTML.includes("data-part=\"body\"") };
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
    expect(member.engineState, expected).toEqual(goat.engineState);
    if (expected === "working" || expected === "reading") {
      expect(goat.engineState).toBe(expected === "reading" ? "listening" : "working");
      expect(member.eyes).toBe(2);
    }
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
    await settledEyes(host);
    const first = host.querySelector("svg.grokbot");
    expect(first).not.toBeNull();
    for (let i = 0; i < 3; i++) draw(main);
    expect(host.querySelector("svg.grokbot")).toBe(first);
  }
  root.unmount();
  host.remove();
});

it("keeps the page's one moving face on the same bot while running cards log new lines", async () => {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const card = (id: string, at: number) => ({ ...base(), id, status: "running", updatedAt: new Date(at).toISOString() }) as Goat2SidebarCard;
  const t0 = Date.now() - 10_000;
  const draw = (a: number, b: number) => flushSync(() => root.render(<>
    <span data-bot="a"><V1BotFaceForCards face={{ shape: "cloud", color: "moss" }} main={false} size={40} place="list" card={card("a", a)} workers={[]} waitingCount={0} /></span>
    <span data-bot="b"><V1BotFaceForCards face={{ shape: "bean", color: "clay" }} main={false} size={40} place="list" card={card("b", b)} workers={[]} waitingCount={0} /></span>
  </>));
  const moving = () => ["a", "b"].filter((id) => host.querySelector(`[data-bot=${id}] [data-face-engine="working"]`) !== null);
  // b's run started last, so b moves (v1 FaceMotionArbiter: the newest start wins).
  draw(t0, t0 + 1_000);
  // Both faces claim motion once their IntersectionObservers report them on screen (see settledEyes).
  await vi.waitFor(() => expect(moving()).toEqual(["b"]), { timeout: 5000 });
  // a logs new lines: its card time moves past b's, but its run did not start again.
  for (let i = 1; i <= 3; i++) {
    draw(t0 + 2_000 * i, t0 + 1_000);
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(moving(), String(i)).toEqual(["b"]);
  }
  root.unmount();
  host.remove();
});



// PRD part6 appearance: Settings > Appearance "Reduce motion" also stills bot faces, not only the OS setting.
it("stops the moving face when Reduce motion is on in Settings", async () => {
  const at = new Date().toISOString();
  const running = { ...base(), status: "running", updatedAt: at } as Goat2SidebarCard;
  const moving = await drawn(true, running, 0, false);
  expect(moving.state).toBe("working");
  expect(moving.engineState).toBe("working");

  setReducedMotion(true);
  try {
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    flushSync(() => root.render(<V1BotFaceForCards face={{ shape: "cloud", color: "moss" }} main size={40} place="header" card={running} workers={[]} waitingCount={0} reading={false} />));
    await new Promise((resolve) => setTimeout(resolve, 300));
    expect(host.querySelector<HTMLElement>("[data-bot-face]")!.dataset.botFace).toBe("working");
    expect(host.querySelector("svg.grokbot")).toBeNull();
    root.unmount();
    host.remove();
  } finally {
    setReducedMotion(false);
  }
});

it("renders host-stored hex colors on member bot faces without falling back to zinc", () => {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  try {
    for (const [input, expected] of [
      ["#D6A23F", "#D6A23F"],
      ["#e9782f", "#E9782F"],
      ["#12ab34", "#12AB34"],
      ["wheat", "#D6A23F"],
      ["invalid", "#18181B"],
    ] as const) {
      flushSync(() => root.render(<BotFaceDrawing shape="cloud" color={input} main={false} size={40} place="list" state="idle" />));
      const body = host.querySelector<SVGPathElement>('[data-part="body"]')!;
      expect(body.getAttribute("fill"), input).toBe(expected);
    }
  } finally {
    root.unmount();
    host.remove();
  }
});


it("paints the horn overlap the same colour as the head on light and dark surfaces", async () => {
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  try {
    flushSync(() => root.render(<BotFaceDrawing main shape="goat" color="zinc" size={96} place="header" state="idle" />));
    await vi.waitFor(() => expect(host.querySelector('[data-goat-feature="horn"]')).not.toBeNull());
    const face = host.querySelector<HTMLElement>("[data-bot-face]")!;
    const horn = face.querySelector('[data-goat-feature="horn"]')!;
    const head = face.querySelector("[data-face-eyes]")!.previousElementSibling!;
    const canvas = document.createElement("canvas");
    canvas.width = 2;
    canvas.height = 1;
    const ctx = canvas.getContext("2d")!;
    for (const [ink, surface] of [["#eae9e6", "#1c1c1c"], ["#222221", "#ffffff"]] as const) {
      face.style.setProperty("--foreground", ink);
      face.style.setProperty("--background", surface);
      ctx.clearRect(0, 0, 2, 1);
      ctx.fillStyle = getComputedStyle(horn).fill;
      ctx.fillRect(1, 0, 1, 1);
      ctx.fillStyle = getComputedStyle(head).fill;
      ctx.fillRect(0, 0, 2, 1);
      const pixels = ctx.getImageData(0, 0, 2, 1).data;
      expect(pixels[3]).toBe(255);
      expect(pixels.slice(4)).toEqual(pixels.slice(0, 4));
    }
  } finally {
    root.unmount();
    host.remove();
  }
});
