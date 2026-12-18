// @vitest-environment jsdom
import { RegistryContext } from "@effect/atom-react";
import { Atom, AtomRegistry } from "effect/reactivity";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vite-plus/test";

import { PaneVisibilityProvider } from "../lib/paneVisibility";
import { resetForegroundResumeCoordinatorForTests } from "./foreground-resume-coordinator";
import { useFrameAtomValue } from "./use-frame-atom-value";
import { useAtomValueHeldWhileHidden, useAtomValueWhileVisible } from "./use-visible-atom-value";

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
});
afterEach(() => {
  resetForegroundResumeCoordinatorForTests();
});

function mountPane(registry: AtomRegistry.AtomRegistry, child: ReactNode) {
  const root = createRoot(document.createElement("div"));
  const render = (visible: boolean) =>
    act(() =>
      root.render(
        <RegistryContext.Provider value={registry}>
          <PaneVisibilityProvider visible={visible}>{child}</PaneVisibilityProvider>
        </RegistryContext.Provider>,
      ),
    );
  return { render, unmount: () => act(() => root.unmount()) };
}

function makeDerived() {
  const source = Atom.make(0).pipe(Atom.keepAlive);
  const counts = { builds: 0 };
  const derived = Atom.make((get) => {
    counts.builds += 1;
    return get(source) * 10;
  });
  return { source, derived, counts };
}

describe("atom reads in a hidden workspace pane", () => {
  it("useAtomValueWhileVisible drops the subscription, renders nothing and recomputes nothing while hidden", () => {
    const registry = AtomRegistry.make();
    const { source, derived, counts } = makeDerived();
    let renders = 0;
    let shown = -1;
    function Reader() {
      // The caller asks for a visible read; the hidden pane still wins.
      shown = useAtomValueWhileVisible(derived, true);
      renders += 1;
      return null;
    }
    const pane = mountPane(registry, <Reader />);
    pane.render(true);
    // The hook's first update after mount also settles its pause state; measure from a settled reader.
    act(() => registry.set(source, 0.5));
    expect(shown).toBe(5);
    const visibleRenders = renders;

    pane.render(false);
    const hiddenBuilds = counts.builds;
    for (let tick = 1; tick <= 30; tick += 1) act(() => registry.set(source, tick));
    expect(renders, "30 atom changes in a hidden pane").toBe(visibleRenders);
    expect(counts.builds - hiddenBuilds, "no recomputation while hidden").toBe(0);
    expect(shown).toBe(5);

    pane.render(true);
    expect(shown).toBe(300);
    expect(renders, "one catch-up render").toBe(visibleRenders + 1);
    act(() => registry.set(source, 31));
    expect(shown).toBe(310);
    pane.unmount();
  });

  it("useAtomValueHeldWhileHidden keeps the atom alive but renders nothing until the pane shows", () => {
    const registry = AtomRegistry.make();
    const { source, derived } = makeDerived();
    let renders = 0;
    let shown = -1;
    function Reader() {
      shown = useAtomValueHeldWhileHidden(derived);
      renders += 1;
      return null;
    }
    const pane = mountPane(registry, <Reader />);
    pane.render(true);
    const visibleRenders = renders;

    pane.render(false);
    for (let tick = 1; tick <= 30; tick += 1) act(() => registry.set(source, tick));
    expect(renders).toBe(visibleRenders);
    expect(shown).toBe(0);
    expect(registry.getNodes().has(derived), "the atom keeps its node while hidden").toBe(true);

    pane.render(true);
    expect(shown).toBe(300);
    expect(renders).toBe(visibleRenders + 1);
    pane.render(false);
    pane.render(true);
    expect(renders, "nothing changed, nothing renders").toBe(visibleRenders + 1);
    pane.unmount();
  });

  it("useFrameAtomValue holds streamed changes in a hidden pane and renders the latest once on return", () => {
    const registry = AtomRegistry.make();
    const text = Atom.make("").pipe(Atom.keepAlive);
    let renders = 0;
    let shown = "";
    function Leaf() {
      shown = useFrameAtomValue(text);
      renders += 1;
      return null;
    }
    const pane = mountPane(registry, <Leaf />);
    pane.render(true);
    const visibleRenders = renders;
    pane.render(false);
    let streamed = "";
    for (let chunk = 0; chunk < 50; chunk += 1) {
      streamed += "x";
      act(() => registry.set(text, streamed));
    }
    expect(renders, "50 streamed chunks in a hidden pane").toBe(visibleRenders);
    pane.render(true);
    expect(shown).toBe(streamed);
    expect(renders).toBe(visibleRenders + 1);
    pane.unmount();
  });
});
