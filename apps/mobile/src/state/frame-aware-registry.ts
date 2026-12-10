import type { Atom } from "effect/reactivity";
import { AtomRegistry } from "effect/reactivity";

/** Asks for one callback at the next frame and returns a function that cancels it. */
export type FrameRequest = (flush: () => void) => () => void;

/** The phone's frame clock. Looked up per call; while the app is in the background no frame comes, so nothing renders. */
export const requestAnimationFrameFlush: FrameRequest = (flush) => {
  const id = requestAnimationFrame(() => flush());
  return () => cancelAnimationFrame(id);
};

/**
 * React subscriber notifications waiting for the next frame. Changes an atom makes on its own (the runtime's thread
 * and shell streams, effects) reach React once per frame, so bursts from separate tasks (socket batches, per-thread
 * text flushes, card pushes) commit together. A write (set, update, modify, refresh, reset) first delivers what
 * waits, in the order the atoms first changed, and then notifies at once, so typing and taps never wait for a frame.
 */
class FrameNotifications {
  private readonly pending = new Set<() => void>();
  private cancelFrame: (() => void) | undefined = undefined;
  private immediateDepth = 0;

  constructor(private readonly requestFrame: FrameRequest) {}

  write<A>(run: () => A): A {
    // A waiting subscriber that throws must not cost the write: the write lands, then the error is raised.
    let failure: { readonly error: unknown } | undefined;
    try {
      this.flush();
    } catch (error) {
      failure = { error };
    }
    const result = this.immediately(run);
    if (failure !== undefined) throw failure.error;
    return result;
  }

  immediately<A>(run: () => A): A {
    this.immediateDepth += 1;
    try {
      return run();
    } finally {
      this.immediateDepth -= 1;
    }
  }

  notify(deliver: () => void): void {
    if (this.immediateDepth > 0) {
      deliver();
      return;
    }
    this.pending.add(deliver);
    if (this.cancelFrame === undefined) {
      this.cancelFrame = this.requestFrame(() => {
        this.cancelFrame = undefined;
        this.flush();
      });
    }
  }

  forget(deliver: () => void): void {
    this.pending.delete(deliver);
  }

  flush(): void {
    const cancel = this.cancelFrame;
    this.cancelFrame = undefined;
    cancel?.();
    // A delivery that makes another atom change adds to the set; iteration reaches it in this same flush.
    let failure: { readonly error: unknown } | undefined;
    for (const deliver of this.pending) {
      this.pending.delete(deliver);
      try {
        deliver();
      } catch (error) {
        failure ??= { error };
      }
    }
    if (failure !== undefined) throw failure.error;
  }

  dispose(): void {
    const cancel = this.cancelFrame;
    this.cancelFrame = undefined;
    cancel?.();
    this.pending.clear();
  }
}

type RegistryNode = Parameters<AtomRegistry.AtomRegistry["scheduleNodeRemoval"]>[0];

class FrameAwareRegistry implements AtomRegistry.AtomRegistry {
  readonly [AtomRegistry.TypeId]: AtomRegistry.TypeId = AtomRegistry.TypeId;

  constructor(
    private readonly inner: AtomRegistry.AtomRegistry,
    private readonly frames: FrameNotifications,
    private readonly deferSubscribers: boolean,
  ) {}

  get scheduler() {
    return this.inner.scheduler;
  }
  get schedulerAsync() {
    return this.inner.schedulerAsync;
  }
  get preloadedSerializable() {
    return this.inner.preloadedSerializable;
  }
  get onNodeAdded() {
    return this.inner.onNodeAdded;
  }
  set onNodeAdded(listener: AtomRegistry.AtomRegistry["onNodeAdded"]) {
    this.inner.onNodeAdded = listener;
  }
  get onNodeRemoved() {
    return this.inner.onNodeRemoved;
  }
  set onNodeRemoved(listener: AtomRegistry.AtomRegistry["onNodeRemoved"]) {
    this.inner.onNodeRemoved = listener;
  }

  readonly getNodes = () => this.inner.getNodes();
  readonly ensureNode = <A>(atom: Atom.Atom<A>) => this.inner.ensureNode(atom);
  readonly get = <A>(atom: Atom.Atom<A>): A => this.inner.get(atom);
  readonly mount = <A>(atom: Atom.Atom<A>) => this.inner.mount(atom);
  readonly refresh = <A>(atom: Atom.Atom<A>) => this.frames.write(() => this.inner.refresh(atom));
  readonly set = <R, W>(atom: Atom.Writable<R, W>, value: W) =>
    this.frames.write(() => this.inner.set(atom, value));
  readonly setSerializable = (key: string, encoded: unknown) => this.inner.setSerializable(key, encoded);
  readonly modify = <R, W, A>(atom: Atom.Writable<R, W>, f: (_: R) => [returnValue: A, nextValue: W]) =>
    this.frames.write(() => this.inner.modify(atom, f));
  readonly update = <R, W>(atom: Atom.Writable<R, W>, f: (_: R) => W) =>
    this.frames.write(() => this.inner.update(atom, f));
  readonly reset = () => this.frames.write(() => this.inner.reset());
  readonly dispose = () => {
    this.frames.dispose();
    this.inner.dispose();
  };

  readonly subscribe = <A>(
    atom: Atom.Atom<A>,
    f: (_: A) => void,
    options?: { readonly immediate?: boolean },
  ): (() => void) => {
    if (!this.deferSubscribers) return this.inner.subscribe(atom, f, options);
    let latest: { readonly value: A } | undefined;
    const deliver = () => {
      if (latest !== undefined) f(latest.value);
    };
    const listen = (value: A) => {
      latest = { value };
      this.frames.notify(deliver);
    };
    const remove =
      options?.immediate === true
        ? this.frames.immediately(() => this.inner.subscribe(atom, listen, options))
        : this.inner.subscribe(atom, listen, options);
    return () => {
      this.frames.forget(deliver);
      remove();
    };
  };

  scheduleNodeRemoval(node: RegistryNode): void {
    this.inner.scheduleNodeRemoval(node);
  }
}

export interface FrameAwareRegistries {
  /** The app's registry: subscribers hear every change at once; its writes deliver waiting render updates first. */
  readonly registry: AtomRegistry.AtomRegistry;
  /** For streamed render leaves only (useFrameAtomValue): subscribers hear an atom's own changes once per frame. */
  readonly renderRegistry: AtomRegistry.AtomRegistry;
}

const renderRegistries = new WeakMap<AtomRegistry.AtomRegistry, AtomRegistry.AtomRegistry>();

export function makeFrameAwareRegistries(
  inner: AtomRegistry.AtomRegistry,
  requestFrame: FrameRequest = requestAnimationFrameFlush,
): FrameAwareRegistries {
  const frames = new FrameNotifications(requestFrame);
  const registry = new FrameAwareRegistry(inner, frames, false);
  const renderRegistry = new FrameAwareRegistry(inner, frames, true);
  renderRegistries.set(registry, renderRegistry);
  return { registry, renderRegistry };
}

/**
 * The frame-batched view of a registry made by makeFrameAwareRegistries (the app's), or the registry itself for any
 * other registry (tests, harnesses), whose subscribers keep hearing every change at once.
 */
export function frameRenderRegistry(registry: AtomRegistry.AtomRegistry): AtomRegistry.AtomRegistry {
  return renderRegistries.get(registry) ?? registry;
}
