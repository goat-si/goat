// The engine that does not arrive: the still face stays, and nothing else on the page notices.
import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { BotFaceDrawing } from "./BotFaceV1.tsx";
import { playFace } from "./faceStage.ts";

const failures: unknown[] = [];
const note = (event: Event) => failures.push(event);
const RealWorker = globalThis.Worker;
let made = 0;
const realNow = performance.now.bind(performance);
let later = 0;

let host: HTMLElement;
let root: ReturnType<typeof createRoot>;
beforeEach(() => {
  failures.length = made = 0;
  // Each test starts after the pause that the failure before it caused.
  later += 60_000;
  vi.spyOn(performance, "now").mockImplementation(() => realNow() + later);
  window.addEventListener("unhandledrejection", note);
  window.addEventListener("error", note);
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(() => {
  root.unmount();
  host.remove();
  globalThis.Worker = RealWorker;
  vi.restoreAllMocks();
  window.removeEventListener("unhandledrejection", note);
  window.removeEventListener("error", note);
});
/** Another attempt would start in the turn that learns of the failure, so a few frames show that there is none. */
async function frames(count: number): Promise<void> {
  for (let i = 0; i < count; i++) await new Promise(requestAnimationFrame);
}
const draw = (state: "idle" | "working") => flushSync(() => root.render(<BotFaceDrawing shape="goat" color="zinc" main size={100} place="header" state={state} />));

class MissingFile extends RealWorker {
  constructor() {
    // An address with nothing behind it. The test server answers a missing path with the app's page, after up to 3 s.
    const gone = URL.createObjectURL(new Blob([]));
    URL.revokeObjectURL(gone);
    super(gone, { type: "module" });
    made++;
  }
}
class Refused {
  constructor() {
    made++;
    throw new Error("refused");
  }
}

it.each([["its file is missing", MissingFile], ["the browser refuses it", Refused]])("keeps the still face when the worker does not start: %s", async (_, Broken) => {
  globalThis.Worker = Broken as unknown as typeof Worker;
  draw("idle");
  await vi.waitFor(() => expect(made).toBe(1), { timeout: 5000 });
  await vi.waitFor(() => expect(host.querySelector("canvas")).toBeNull(), { timeout: 5000 });
  draw("working");
  playFace(document.body, "nod");
  await frames(10);
  const face = host.querySelector<HTMLElement>("[data-face]")!;
  expect(face.dataset.face).toBe("working");
  expect(getComputedStyle(face).visibility).toBe("visible");
  expect(host.querySelector("canvas")).toBeNull();
  // It is not asked for again at once.
  expect(made).toBe(1);
  expect(failures).toEqual([]);
});

const list = () => flushSync(() => root.render(<>{Array.from({ length: 20 }, (_, i) => <BotFaceDrawing key={i} shape="cat" color="ember" main={false} size={40} place="list" state="working" seed={"bot-" + i} />)}</>));

it.each([["its file is missing", MissingFile], ["the browser refuses it", Refused]])("asks for the worker once for a whole list: %s", async (_, Broken) => {
  globalThis.Worker = Broken as unknown as typeof Worker;
  list();
  await vi.waitFor(() => expect(made).toBe(1), { timeout: 5000 });
  await vi.waitFor(() => expect(host.querySelector("canvas")).toBeNull(), { timeout: 10_000 });
  await frames(10);
  expect(made).toBe(1);
});

it("tries again by itself after a pause", async () => {
  globalThis.Worker = Refused as unknown as typeof Worker;
  const timers = vi.spyOn(window, "setTimeout");
  list();
  const retry = await vi.waitFor(() => {
    const call = timers.mock.calls.find(([, ms]) => (ms ?? 0) >= 30_000);
    expect(call).toBeDefined();
    return call?.[0] as () => void;
  }, { timeout: 5000 });
  expect(host.querySelector("canvas")).toBeNull();
  globalThis.Worker = RealWorker;
  later += 31_000;
  retry();
  await vi.waitFor(() => expect(host.querySelectorAll("[data-face-live]")).toHaveLength(1), { timeout: 5000 });
});
