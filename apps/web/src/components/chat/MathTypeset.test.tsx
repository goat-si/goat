import katex from "katex";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, expect, it, vi } from "vitest";
import { noteIdleReclaimCandidate } from "../../lib/idleMemoryReclaim";
import MathTypeset from "./MathTypeset";

afterEach(() => { vi.restoreAllMocks(); });

it("typesets a formula once until the window hides or memory runs low", () => {
  const typeset = vi.spyOn(katex, "renderToString");
  const show = () => renderToStaticMarkup(<MathTypeset tex="a^2 + b^2" display={false} fallback="a^2" />);
  const first = show();
  noteIdleReclaimCandidate("thread-switch");
  expect(show()).toBe(first);
  expect(typeset).toHaveBeenCalledTimes(1);
  noteIdleReclaimCandidate("window-hidden");
  expect(show()).toBe(first);
  expect(typeset).toHaveBeenCalledTimes(2);
  noteIdleReclaimCandidate("memory-watchdog");
  expect(show()).toBe(first);
  expect(typeset).toHaveBeenCalledTimes(3);
});
