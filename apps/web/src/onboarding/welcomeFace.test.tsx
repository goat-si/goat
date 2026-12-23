// @vitest-environment jsdom
// GOAT as the guide of the first run: what it looks at and plays while the flow moves on, never what the flow waits for.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { WelcomeShell } from "./WelcomeShell.tsx";

const face = vi.hoisted(() => ({ did: [] as string[] }));
vi.mock("../surfaces.ts", () => ({ V1BotFaceAt: ({ state }: { state: string }) => <span data-face-state={state} /> }));
vi.mock("../face/faceStage.ts", () => ({
  playFace: (_root: Node, move: string) => face.did.push(move),
  lookFace: (_root: Node, target: Element) => face.did.push("look at " + (target.tagName === "INPUT" ? "field" : "content")),
}));
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLElement;
let root: Root;
const matchMedia = window.matchMedia;
beforeEach(() => {
  vi.useFakeTimers();
  face.did.length = 0;
  window.matchMedia = () => ({ matches: false }) as MediaQueryList;
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  window.matchMedia = matchMedia;
  vi.useRealTimers();
});
const show = (props: Partial<Parameters<typeof WelcomeShell>[0]> & { stage: number }) =>
  act(() => root.render(<WelcomeShell {...props}>{props.children ?? <button type="button">Go</button>}</WelcomeShell>));
const pass = (ms: number) => act(() => vi.advanceTimersByTime(ms));
const state = () => host.querySelector<HTMLElement>("[data-face-state]")!.dataset.faceState;
const did = () => face.did.splice(0);

it("wakes after the first moment asleep and hops once it is awake", () => {
  show({ stage: 0 });
  expect(state()).toBe("sleeping");
  pass(800);
  expect(state()).toBe("idle");
  expect(did()).toEqual([]);
  pass(1500);
  expect(did()).toEqual(["hop"]);
});

it("wakes on time while agents and machines arrive", () => {
  show({ stage: 0, agents: null });
  pass(600);
  show({ stage: 0, agents: 1 });
  pass(150);
  show({ stage: 0, agents: 2, machines: 2 });
  expect(state()).toBe("sleeping");
  pass(50);
  expect(state()).toBe("idle");
});

it.each([-3_600_000, 3_600_000])("keeps its time when the system clock is set by %i ms", (jump) => {
  show({ stage: 0 });
  vi.setSystemTime(Date.now() + jump);
  pass(799);
  expect(state()).toBe("sleeping");
  pass(1);
  expect(state()).toBe("idle");
  show({ stage: 4 });
  vi.setSystemTime(Date.now() + jump);
  pass(3999);
  expect(state()).toBe("finished");
  pass(1);
  expect(state()).toBe("idle");
});

it("drops the greeting's hop when the person is faster", () => {
  show({ stage: 0 });
  pass(900);
  show({ stage: 1, children: <input /> });
  pass(5000);
  expect(did()).toEqual(["look at field"]);
});

it("follows the text of the name and nods when it is saved", () => {
  show({ stage: 1, children: <input /> });
  pass(500);
  did();
  act(() => host.querySelector("input")!.dispatchEvent(new Event("input", { bubbles: true })));
  expect(did()).toEqual(["look at field"]);
  show({ stage: 1, saving: true, children: <input /> });
  expect(state()).toBe("connecting");
  show({ stage: 2 });
  expect(state()).toBe("idle");
  pass(1000);
  expect(did()).toEqual(["nod", "look at content"]);
});

it("dips the head once on an error and keeps its face", () => {
  show({ stage: 1 });
  pass(500);
  did();
  show({ stage: 1, failed: true });
  show({ stage: 1, failed: true });
  expect(did()).toEqual(["nod"]);
  expect(state()).toBe("idle");
});

it("hops for a machine that joins and nods for an agent that connects, not for one that is checked again", () => {
  show({ stage: 2, machines: 1 });
  pass(500);
  did();
  show({ stage: 2, machines: 2 });
  expect(did()).toEqual(["hop"]);
  show({ stage: 2, machines: 1 });
  show({ stage: 2, machines: 2 });
  expect(did(), "the same machine is back").toEqual([]);
  show({ stage: 3, machines: 2, agents: null });
  pass(500);
  did();
  show({ stage: 3, machines: 2, agents: 1 });
  expect(did(), "the list has just arrived").toEqual([]);
  show({ stage: 3, machines: 2, agents: 2 });
  expect(did()).toEqual(["nod"]);
  show({ stage: 3, machines: 2, agents: 1 });
  show({ stage: 3, machines: 2, agents: 2 });
  expect(did()).toEqual([]);
});

it("celebrates at the end, then faces the person", () => {
  show({ stage: 4 });
  expect(state()).toBe("finished");
  pass(1200);
  expect(did()).toEqual(["spin"]);
  pass(3000);
  expect(state()).toBe("idle");
});
