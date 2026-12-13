// @vitest-environment jsdom
import { RegistryContext } from "@effect/atom-react";
import { Atom, AtomRegistry } from "effect/reactivity";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

import {
  attachForegroundResumeAppState,
  installForegroundResumeCoordinator,
  resetForegroundResumeCoordinatorForTests,
} from "./foreground-resume-coordinator";
import { useAtomValueWhileVisible } from "./use-visible-atom-value";

function createMockAppState() {
  const listeners = new Map<string, Set<(state?: string) => void>>();
  let currentState = "active";
  return {
    get currentState() {
      return currentState;
    },
    addEventListener(type: "change" | "blur" | "focus", listener: (state?: string) => void) {
      const set = listeners.get(type) ?? new Set();
      set.add(listener);
      listeners.set(type, set);
      return {
        remove() {
          set.delete(listener);
        },
      };
    },
    emit(nextState: string) {
      currentState = nextState;
      for (const listener of [...(listeners.get("change") ?? [])]) {
        listener(nextState);
      }
    },
  };
}

afterEach(() => {
  resetForegroundResumeCoordinatorForTests();
  vi.useRealTimers();
});

describe("useAtomValueWhileVisible", () => {
  it("performs zero derived-atom recomputations and zero renders while hidden or backgrounded, then commits once on afterPaint", () => {
    vi.useFakeTimers();
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const mockAppState = createMockAppState();
    attachForegroundResumeAppState(mockAppState, "ios");

    const registry = AtomRegistry.make();
    const source = Atom.make(0).pipe(Atom.keepAlive);
    let recomputations = 0;
    const derived = Atom.make((get) => {
      recomputations += 1;
      return get(source) * 10;
    });

    let renders = 0;
    let shown: number | undefined;
    function Consumer(props: { readonly visible: boolean }) {
      shown = useAtomValueWhileVisible(derived, props.visible);
      renders += 1;
      return null;
    }

    const root = createRoot(document.createElement("div"));
    const render = (visible: boolean) =>
      act(() =>
        root.render(
          <RegistryContext.Provider value={registry}>
            <Consumer visible={visible} />
          </RegistryContext.Provider>,
        ),
      );

    render(true);
    expect(shown).toBe(0);
    expect(recomputations).toBe(1);

    // Covered / hidden offscreen tab: 0 recomputations and 0 renders across streaming ticks.
    render(false);
    const hiddenRecomputes = recomputations;
    const hiddenRenders = renders;
    for (let tick = 1; tick <= 5; tick += 1) {
      act(() => registry.set(source, tick));
    }
    expect(recomputations - hiddenRecomputes).toBe(0);
    expect(renders - hiddenRenders).toBe(0);
    expect(shown).toBe(0);

    // Active foreground reveal is synchronous (tab switch stays instant).
    render(true);
    expect(shown).toBe(50);

    // Backgrounding pauses both recomputations and React renders.
    act(() => {
      mockAppState.emit("background");
    });
    const bgRecomputes = recomputations;
    const bgRenders = renders;
    for (let tick = 6; tick <= 12; tick += 1) {
      act(() => registry.set(source, tick));
    }
    expect(recomputations - bgRecomputes).toBe(0);
    expect(renders - bgRenders).toBe(0);
    expect(shown).toBe(50);

    // Frame 0 of warm resume ("active"): still 0 synchronous store renders before afterPaint!
    act(() => {
      mockAppState.emit("active");
    });
    expect(renders - bgRenders).toBe(0);
    expect(shown).toBe(50);

    // After afterPaint fires, 1 coalesced commit surfaces the latest value (120).
    act(() => {
      vi.advanceTimersByTime(150);
    });
    expect(shown).toBe(120);
    expect(recomputations - bgRecomputes).toBe(1);

    act(() => root.unmount());
  });

  it("never returns a previous atom's stale value when the atom identity changes while hidden", () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const registry = AtomRegistry.make();
    const atomA = Atom.make("alpha").pipe(Atom.keepAlive);
    const atomB = Atom.make("beta").pipe(Atom.keepAlive);
    let shown: string | undefined;

    function Consumer(props: { readonly atom: Atom.Atom<string>; readonly visible: boolean }) {
      shown = useAtomValueWhileVisible(props.atom, props.visible);
      return null;
    }

    const root = createRoot(document.createElement("div"));
    act(() =>
      root.render(
        <RegistryContext.Provider value={registry}>
          <Consumer atom={atomA} visible={false} />
        </RegistryContext.Provider>,
      ),
    );
    expect(shown).toBe("alpha");

    act(() =>
      root.render(
        <RegistryContext.Provider value={registry}>
          <Consumer atom={atomB} visible={false} />
        </RegistryContext.Provider>,
      ),
    );
    expect(shown).toBe("beta");

    act(() => root.unmount());
  });

  it("performs 0 re-renders on hidden consumers across background -> Frame 0 -> afterPaint -> deferred and still reveals synchronously on tab switch", () => {
    vi.useFakeTimers();
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const mockAppState = createMockAppState();
    const registry = AtomRegistry.make();
    const source = Atom.make(1).pipe(Atom.keepAlive);
    const stopCoordinator = installForegroundResumeCoordinator(mockAppState, "ios");
    let renders = 0;
    let shown = -1;

    function Consumer(props: { readonly visible: boolean }) {
      renders += 1;
      shown = useAtomValueWhileVisible(source, props.visible);
      return null;
    }

    const root = createRoot(document.createElement("div"));
    const render = (visible: boolean) =>
      act(() =>
        root.render(
          <RegistryContext.Provider value={registry}>
            <Consumer visible={visible} />
          </RegistryContext.Provider>,
        ),
      );

    // Start visible, background, then hide the tab before resume completes (exercises stale-pause edge case).
    render(true);
    expect(shown).toBe(1);
    act(() => mockAppState.emit("background"));
    render(false);
    const hiddenBaselineRenders = renders;

    // Full warm resume + another background/resume cycle while hidden: ZERO re-renders!
    act(() => registry.set(source, 42));
    act(() => mockAppState.emit("active"));
    act(() => vi.advanceTimersByTime(1000));
    act(() => mockAppState.emit("background"));
    act(() => registry.set(source, 99));
    act(() => mockAppState.emit("active"));
    act(() => vi.advanceTimersByTime(1000));
    expect(renders - hiddenBaselineRenders).toBe(0);
    expect(shown).toBe(1);

    // Switching back to the tab in active foreground reveals 99 synchronously on the first render.
    render(true);
    expect(shown).toBe(99);

    act(() => root.unmount());
    stopCoordinator();
  });
});
