// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { focusInto } from "./focusInto.ts";

let frames: FrameRequestCallback[];
const runFrames = () => { for (const frame of frames.splice(0)) frame(0); };

beforeEach(() => {
  frames = [];
  vi.stubGlobal("requestAnimationFrame", (frame: FrameRequestCallback) => frames.push(frame));
  document.body.innerHTML = '<input id="old"><section id="pane"><button aria-disabled="true">Split</button><button id="zoom">Zoom</button><textarea id="composer"></textarea></section>';
  document.getElementById("old")!.focus();
});
afterEach(() => { vi.unstubAllGlobals(); document.body.innerHTML = ""; });
const pane = () => document.getElementById("pane");

it("leaves the keyboard where the pane's content took it", () => {
  focusInto(pane, () => document.getElementById("composer")!.focus());
  runFrames();
  expect(document.activeElement?.id).toBe("composer");
});

it("never leaves the keyboard in the old pane when the new one has no composer or terminal", () => {
  focusInto(pane, () => {});
  runFrames();
  expect(document.activeElement?.id).toBe("zoom");
});

it("only the last of two moves in one frame checks where the keyboard is", () => {
  focusInto(pane, () => document.getElementById("composer")!.focus());
  focusInto(() => document.body, () => document.getElementById("old")!.focus());
  runFrames();
  expect(document.activeElement?.id).toBe("old");
});
