// The resize handle stands beside the thread list. A drag at the list's scroll bar never resizes the sidebar, and a drag at
// the handle does.
import { useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { cdp, page } from "vitest/browser";
import "../app.css";
import "../index.css";
import { SidebarResizeHandle } from "./SidebarResizeHandle.tsx";

const WIDTH = 236;
let cleanup = () => {};
afterEach(() => cleanup());

const send = (method: string, params: unknown) =>
  (cdp() as unknown as { send(method: string, params: unknown): Promise<unknown> }).send(method, params);

/** A real mouse drag. The test page is a frame, so its place in the window counts. */
async function drag(x: number, y: number, dx: number, dy: number) {
  const frame = window.frameElement?.getBoundingClientRect() ?? { left: 0, top: 0, width: innerWidth };
  const scale = frame.width / innerWidth;
  const at = (type: string, px: number, py: number, buttons: number) => send("Input.dispatchMouseEvent", {
    type, x: frame.left + px * scale, y: frame.top + py * scale, button: type === "mouseMoved" && buttons === 0 ? "none" : "left", buttons, clickCount: 1,
  });
  await at("mouseMoved", x, y, 0);
  await at("mousePressed", x, y, 1);
  for (let step = 1; step <= 4; step++) await at("mouseMoved", x + (dx * step) / 4, y + (dy * step) / 4, 1);
  await at("mouseReleased", x + dx, y + dy, 0);
}

async function mount() {
  await page.viewport(900, 600);
  const host = document.createElement("div");
  host.setAttribute("data-v1", "");
  host.style.cssText = "position:fixed;left:0;top:0;width:900px;height:600px";
  document.body.append(host);
  const committed: number[] = [];
  function Frame() {
    const [width, setWidth] = useState(WIDTH);
    return (
      <div data-thread-frame="" style={{ ["--goat2-sidebar-width" as string]: `${width}px`, display: "flex", height: "100%" }}>
        <aside style={{ position: "relative", width: "var(--goat2-sidebar-width)", height: "100%", zIndex: 1 }}>
          <div data-list="" style={{ height: "100%", overflowY: "auto" }}><div style={{ height: 4000 }} /></div>
          <SidebarResizeHandle
            width={width} minWidth={200} maxWidth={400} onReset={() => {}}
            onCommitWidth={(next) => { committed.push(next); setWidth(next); }}
          />
        </aside>
        <main style={{ flex: 1 }} />
      </div>
    );
  }
  const root = createRoot(host);
  root.render(<Frame />);
  cleanup = () => { root.unmount(); host.remove(); };
  await expect.poll(() => host.querySelector("[data-list]")).not.toBeNull();
  return { committed, list: host.querySelector<HTMLElement>("[data-list]")!, handle: host.querySelector<HTMLElement>("[data-sidebar-resize-handle]")! };
}

it("leaves the whole scroll bar to the list", async () => {
  const { committed, list, handle } = await mount();
  const edge = list.getBoundingClientRect().right;
  for (const inset of [1, 2, 3, 5]) expect(handle.contains(document.elementFromPoint(edge - inset, 300)), `${inset}px from the edge`).toBe(false);
  await drag(edge - 3, 40, 0, 200);
  await drag(edge - 3, 40, 60, 0);
  expect(committed).toEqual([]);
});

it("resizes from the handle, which starts at the sidebar's edge", async () => {
  const { committed, list, handle } = await mount();
  const edge = list.getBoundingClientRect().right;
  const box = handle.getBoundingClientRect();
  expect(box.left).toBe(edge);
  expect(box.width).toBeGreaterThanOrEqual(10);
  const line = handle.querySelector("[data-sidebar-resize-hairline]")!.getBoundingClientRect();
  expect(line.left + line.width / 2).toBeCloseTo(edge, 1);
  await drag(edge + 4, 300, 40, 0);
  await expect.poll(() => committed).toEqual([WIDTH + 40]);
});
