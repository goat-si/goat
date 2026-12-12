// @vitest-environment jsdom
// #5628: a second Enter while a send waits on the dock must neither start a second wait nor end the first one's hold
// on its staged uploads.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it } from "vitest";
import { useSendInFlight } from "./sendInFlight.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;
beforeEach(() => {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

function mount() {
  let latest: ReturnType<typeof useSendInFlight> | null = null;
  function Harness() {
    latest = useSendInFlight();
    return null;
  }
  act(() => root.render(createElement(Harness)));
  return () => latest!;
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (cause: unknown) => void;
  const promise = new Promise<T>((done, fail) => {
    resolve = done;
    reject = fail;
  });
  return { promise, resolve, reject };
}

it("lets one send wait at a time and holds until that one settles", async () => {
  const hold = mount();
  const first = deferred<boolean>();
  let secondStarted = false;
  let firstResult: Promise<boolean | null> | null = null;
  act(() => {
    firstResult = hold().run(() => first.promise);
  });
  expect(hold().inFlight).toBe(true);
  let second: boolean | null = true;
  await act(async () => {
    second = await hold().run(async () => {
      secondStarted = true;
      return false;
    });
  });
  expect(second).toBeNull();
  expect(secondStarted).toBe(false);
  expect(hold().inFlight).toBe(true);
  await act(async () => {
    first.resolve(true);
    await firstResult;
  });
  expect(await firstResult).toBe(true);
  expect(hold().inFlight).toBe(false);
});

it("ends the hold when the wait fails", async () => {
  const hold = mount();
  const wait = deferred<boolean>();
  let running: Promise<boolean | null> | null = null;
  act(() => {
    running = hold().run(() => wait.promise);
  });
  await act(async () => {
    wait.reject(new Error("dock closed"));
    await running!.catch(() => undefined);
  });
  expect(hold().inFlight).toBe(false);
  // The next send waits again.
  let started = false;
  await act(async () => {
    await hold().run(async () => {
      started = true;
      return true;
    });
  });
  expect(started).toBe(true);
});
