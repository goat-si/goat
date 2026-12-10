// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { AnimatedBotFace } from "./AnimatedBotFace";
import { GOAT_BOT_HEAD_PATH } from "@goat/client-runtime/goatBot";
import { faceArt } from "./faceArt";
import { SHAPES } from "@goat2/bot-face";

it("mounts the spring renderer on the profile artwork, changes state in place and releases the pointer listener", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  const detach = vi.spyOn(window, "removeEventListener");
  const draw = (state: "idle" | "working") =>
    act(() =>
      root.render(
        <AnimatedBotFace main={false} size={40} color="#123456" shape="bean" state={state} />,
      ),
    );
  try {
    draw("idle");
    const svg = host.querySelector("svg")!;
    expect(svg.querySelector('[data-part="body"]')?.getAttribute("d")).toBe(SHAPES.bean.body);
    const eyes = svg.querySelector("[data-face-eyes]")!;
    expect(eyes.querySelectorAll("g > path")).toHaveLength(2);
    const paths = () =>
      [...eyes.querySelectorAll("path")].map((path) => path.getAttribute("d")).join(" ");
    const centres = { left: 0, right: 0, y: 0 };
    expect(paths()).toBe(faceArt("idle", centres).eyes);
    draw("working");
    expect(paths()).toBe(faceArt("working", centres).eyes);
    expect(host.querySelector("svg")).toBe(svg);
    expect(svg.querySelector("clipPath path")?.getAttribute("d")).toBe(SHAPES.bean.body);
    await vi.waitFor(() =>
      expect(eyes.firstElementChild?.getAttribute("transform")).toContain("matrix"),
    );
    expect(svg.querySelector('[data-part="body"]')?.getAttribute("fill")).toBe("#123456");
  } finally {
    act(() => root.unmount());
    expect(detach).toHaveBeenCalledWith("pointermove", expect.any(Function));
    detach.mockRestore();
  }
});

it("builds the moving GOAT from the original front portrait with neutral eye geometry", () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    act(() =>
      root.render(<AnimatedBotFace main shape="goat" color="zinc" size={160} state="idle" />),
    );
    const clippedHead = host.querySelector("clipPath path")!.getAttribute("d");
    const layers = host.querySelector("[data-face-eyes]")!.parentElement!;
    const contours = [...layers.children].filter((node) => node.tagName.toLowerCase() === "path");
    expect(contours).toHaveLength(5);
    const front = contours.at(-1)?.getAttribute("d");
    const rear = contours
      .slice(0, -1)
      .map((node) => node.getAttribute("d"))
      .join(" ");
    expect(front).toBe(clippedHead);
    expect(front + " " + rear).toBe(GOAT_BOT_HEAD_PATH);
    const eyes = host.querySelectorAll("[data-face-eyes] > g");
    for (const [index, eye] of [...eyes].entries()) {
      const values = eye.getAttribute("transform")!.slice(7, -1).split(" ").map(Number);
      expect(values.slice(0, 4)).toEqual([0.15, 0, 0, 0.15]);
      expect(values[4]).toBeCloseTo(index === 0 ? -0.465 : 0.465, 8);
      expect(values[5]).toBeCloseTo(0.06, 8);
    }
  } finally {
    act(() => root.unmount());
  }
});

it("keeps one circular body at the same outline through oblique gaze and a working roll", () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    act(() =>
      root.render(
        <AnimatedBotFace main={false} size={64} color="#123456" shape="round" state="working" />,
      ),
    );
    const svg = host.querySelector("svg")!;
    const player = (
      svg as unknown as {
        __grokbot: {
          spin(direction: number): void;
          _update(dt: number, now: number): void;
          s: { lookX: { snap(x: number): void }; lookY: { snap(y: number): void } };
        };
      }
    ).__grokbot;
    player.s.lookX.snap(0.8);
    player.s.lookY.snap(-0.6);
    player.spin(1);
    const body = svg.querySelector('[data-part="body"]')!;
    for (let frame = 0; frame < 90; frame++) {
      player._update(1 / 60, frame / 60);
      expect(body.parentElement!.querySelectorAll(":scope > path")).toHaveLength(1);
      expect(body.getAttribute("d")).toBe(SHAPES.round.body);
      expect(body.getAttribute("transform")).toBe("scale(.075) translate(-20 -24)");
      const scale = body
        .parentElement!.getAttribute("transform")!
        .match(/scale\(([^ ]+) ([^)]+)\)/)!;
      expect(Number(scale[1])).toBe(Number(scale[2]));
    }
  } finally {
    act(() => root.unmount());
  }
});
