import { Atom, AtomRegistry } from "effect/reactivity";
import { describe, expect, it } from "vite-plus/test";

import { makeFrameAwareRegistries, type FrameRequest } from "./frame-aware-registry";

function frameClock() {
  const due = new Set<() => void>();
  const request: FrameRequest = (flush) => {
    due.add(flush);
    return () => due.delete(flush);
  };
  const run = () => {
    const callbacks = [...due];
    due.clear();
    for (const callback of callbacks) callback();
  };
  return { request, run, pending: () => due.size };
}

function pushedAtom(initial: number) {
  let push: ((value: number) => void) | undefined;
  const atom = Atom.make((get) => {
    push = (value) => get.setSelf(value);
    return initial;
  }).pipe(Atom.keepAlive);
  return {
    atom,
    push: (value: number) => {
      if (push === undefined) throw new Error("atom not built");
      push(value);
    },
  };
}

describe("makeFrameAwareRegistries", () => {
  it("delivers each React subscriber once per frame with its latest value, in first-change order", () => {
    const clock = frameClock();
    const { reactRegistry } = makeFrameAwareRegistries(AtomRegistry.make(), clock.request);
    const a = pushedAtom(0);
    const b = pushedAtom(0);
    const heard: string[] = [];
    reactRegistry.subscribe(a.atom, (value) => heard.push("a" + value));
    reactRegistry.subscribe(b.atom, (value) => heard.push("b" + value));
    b.push(1);
    a.push(1);
    b.push(2);
    expect(heard).toEqual([]);
    expect(clock.pending()).toBe(1);
    clock.run();
    expect(heard).toEqual(["b2", "a1"]);
    clock.run();
    expect(heard).toEqual(["b2", "a1"]);
  });

  it("keeps subscribers outside React synchronous", () => {
    const clock = frameClock();
    const { registry } = makeFrameAwareRegistries(AtomRegistry.make(), clock.request);
    const a = pushedAtom(0);
    const heard: number[] = [];
    registry.subscribe(a.atom, (value) => heard.push(value));
    a.push(1);
    a.push(2);
    expect(heard).toEqual([1, 2]);
    expect(clock.pending()).toBe(0);
  });

  it("a write flushes what waits first, then notifies at once and cancels the frame", () => {
    const clock = frameClock();
    const { registry, reactRegistry } = makeFrameAwareRegistries(AtomRegistry.make(), clock.request);
    const stream = pushedAtom(0);
    const draft = Atom.make("").pipe(Atom.keepAlive);
    const heard: string[] = [];
    reactRegistry.subscribe(stream.atom, (value) => heard.push("stream" + value));
    reactRegistry.subscribe(draft, (value) => heard.push("draft:" + value));
    stream.push(1);
    registry.set(draft, "x");
    reactRegistry.update(draft, (value) => value + "y");
    expect(heard).toEqual(["stream1", "draft:x", "draft:xy"]);
    expect(clock.pending()).toBe(0);
  });

  it("drops a waiting notification once its subscriber unsubscribes", () => {
    const clock = frameClock();
    const { reactRegistry } = makeFrameAwareRegistries(AtomRegistry.make(), clock.request);
    const a = pushedAtom(0);
    const heard: number[] = [];
    const unsubscribe = reactRegistry.subscribe(a.atom, (value) => heard.push(value));
    a.push(1);
    unsubscribe();
    clock.run();
    expect(heard).toEqual([]);
  });

  it("delivers the rest of a frame when one subscriber throws, then reports the error", () => {
    const clock = frameClock();
    const { reactRegistry } = makeFrameAwareRegistries(AtomRegistry.make(), clock.request);
    const a = pushedAtom(0);
    const b = pushedAtom(0);
    const heard: number[] = [];
    reactRegistry.subscribe(a.atom, () => {
      throw new Error("boom");
    });
    reactRegistry.subscribe(b.atom, (value) => heard.push(value));
    a.push(1);
    b.push(1);
    expect(() => clock.run()).toThrow("boom");
    expect(heard).toEqual([1]);
  });

  it("dispose cancels the waiting frame and drops what waits", () => {
    const clock = frameClock();
    const { registry, reactRegistry } = makeFrameAwareRegistries(AtomRegistry.make(), clock.request);
    const a = pushedAtom(0);
    const heard: number[] = [];
    reactRegistry.subscribe(a.atom, (value) => heard.push(value));
    a.push(1);
    registry.dispose();
    expect(clock.pending()).toBe(0);
    expect(heard).toEqual([]);
  });
});
