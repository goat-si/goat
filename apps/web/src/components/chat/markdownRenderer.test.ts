import { describe, expect, it } from "vitest";
import { noteIdleReclaimCandidate } from "../../lib/idleMemoryReclaim";
import { createMarkdownRenderer, unmountedMarkdownForTest } from "./markdownRenderer";

const create = () =>
  createMarkdownRenderer({ remarkPlugins: [], rehypePlugins: [], components: {}, urlTransform: (url) => url });

describe("markdown renderer cache", () => {
  it("keeps text on screen for every user and gives it to the next one after the last unmount", () => {
    const render = create();
    const element = render("**one**");
    const releases = [render.retain("**one**", element), render.retain("**one**", element)];
    for (let index = 0; index < 200; index += 1) render.retain("other " + index, render("other " + index))();
    expect(render("**one**")).toBe(element);
    releases[0]!();
    expect(render("**one**")).toBe(element);
    releases[1]!();
    releases[1]!();
    expect(render("**one**")).toBe(element);
    expect(render("never committed")).not.toBe(render("never committed"));
  });

  it("keeps at most 64 unmounted texts and drops the one unused for longest", () => {
    const render = create();
    const elements = Array.from({ length: 65 }, (_, index) => {
      const element = render("text " + index);
      render.retain("text " + index, element)();
      if (index === 63) render("text 0");
      return element;
    });
    expect(unmountedMarkdownForTest().entries).toBe(64);
    expect(render("text 0")).toBe(elements[0]);
    expect(render("text 1")).not.toBe(elements[1]);
    expect(render("text 64")).toBe(elements[64]);
  });

  it("stays under 4 MiB and does not empty itself for one very large text", () => {
    const render = create();
    const small = render("small");
    render.retain("small", small)();
    const huge = "h".repeat(110_000);
    render.retain(huge, render(huge))();
    expect(render("small")).toBe(small);
    for (let index = 0; index < 20; index += 1) {
      const large = index + "x".repeat(40_000);
      render.retain(large, render(large))();
      expect(unmountedMarkdownForTest().bytes).toBeLessThanOrEqual(4 * 1024 * 1024);
    }
    expect(unmountedMarkdownForTest().entries).toBeGreaterThan(1);
  });

  it("clears the unmounted cache when the window hides or memory watchdog runs", () => {
    const render = create();
    for (const reason of ["window-hidden", "memory-watchdog"] as const) {
      const el = render(`reclaim-${reason}`);
      render.retain(`reclaim-${reason}`, el)();
      expect(unmountedMarkdownForTest().entries).toBeGreaterThan(0);
      noteIdleReclaimCandidate(reason);
      expect(unmountedMarkdownForTest()).toEqual({ entries: 0, bytes: 0 });
    }
  });
});
