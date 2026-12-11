// @vitest-environment jsdom
import { RegistryContext } from "@effect/atom-react";
import { Atom, AtomRegistry } from "effect/reactivity";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

vi.mock("@react-navigation/native", () => ({ useNavigation: () => ({}) }));

import { useAtomValueWhileVisible } from "./home-route-visibility";

// The gate the Android sidebar and the Library tab put on thread shells, which a streaming turn
// rewrites many times a second.
it("renders a hidden list zero times across streaming ticks and shows the latest value on reveal", () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const registry = AtomRegistry.make();
  const shells = Atom.make(0).pipe(Atom.keepAlive);
  let renders = 0;
  let shown: number | undefined;
  function List(props: { readonly visible: boolean }) {
    shown = useAtomValueWhileVisible(shells, props.visible);
    renders += 1;
    return null;
  }
  const root = createRoot(document.createElement("div"));
  const render = (visible: boolean) =>
    act(() =>
      root.render(
        <RegistryContext.Provider value={registry}>
          <List visible={visible} />
        </RegistryContext.Provider>,
      ),
    );

  render(true);
  act(() => registry.set(shells, 1));
  expect(shown).toBe(1);

  render(false);
  const rendersWhenHidden = renders;
  for (let tick = 2; tick <= 6; tick += 1) act(() => registry.set(shells, tick));
  expect(renders - rendersWhenHidden, "re-renders while hidden").toBe(0);
  expect(shown).toBe(1);

  render(true);
  expect(shown).toBe(6);
  act(() => registry.set(shells, 7));
  expect(shown).toBe(7);
  act(() => root.unmount());
});
