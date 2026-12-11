// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it } from "vite-plus/test";

import {
  auxiliaryPaneFocusAfterLayout,
  showAuxiliaryPaneFocus,
  useAuxiliaryPaneFocus,
  type AuxiliaryPaneFocus,
} from "./auxiliary-pane-focus";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe("auxiliary pane focus across a cover/inner display switch", () => {
  const shown: AuxiliaryPaneFocus = { role: "inspector", owned: false, usesSplitView: true };

  it("drops a role a command or sheet showed once the split view comes or goes", () => {
    // Z Fold inner display -> cover display: the split view is gone.
    expect(auxiliaryPaneFocusAfterLayout(shown, false)).toBeNull();
    // Cover -> inner: a role shown on the single-column layout does not pick the new side pane.
    expect(
      auxiliaryPaneFocusAfterLayout({ role: "supplementary", owned: false, usesSplitView: false }, true),
    ).toBeNull();
  });

  it("keeps the same focus object while the split view is unchanged", () => {
    expect(auxiliaryPaneFocusAfterLayout(shown, true)).toBe(shown);
    expect(auxiliaryPaneFocusAfterLayout(null, false)).toBeNull();
  });

  it("keeps a role the focused screen owns: that screen releases it when it loses focus", () => {
    const owned: AuxiliaryPaneFocus = { role: "inspector", owned: true, usesSplitView: true };
    expect(auxiliaryPaneFocusAfterLayout(owned, false)).toBe(owned);
  });

  it("does not downgrade an owned role when its own screen also shows that pane", () => {
    const owned: AuxiliaryPaneFocus = { role: "inspector", owned: true, usesSplitView: true };
    expect(showAuxiliaryPaneFocus(owned, "inspector", true)).toBe(owned);
    expect(auxiliaryPaneFocusAfterLayout(showAuxiliaryPaneFocus(owned, "inspector", true), false)).toBe(
      owned,
    );
    expect(showAuxiliaryPaneFocus(owned, "supplementary", true)).toEqual({
      role: "supplementary",
      owned: false,
      usesSplitView: true,
    });
  });

  it("forgets a shown pane when the workspace folds to the cover display and back", () => {
    let latest: ReturnType<typeof useAuxiliaryPaneFocus> | undefined;
    function Probe(props: { readonly usesSplitView: boolean }) {
      latest = useAuxiliaryPaneFocus(props.usesSplitView);
      return null;
    }
    const root = createRoot(document.createElement("div"));
    act(() => root.render(createElement(Probe, { usesSplitView: true })));
    act(() => latest!.focusAuxiliaryPane("inspector", false));
    expect(latest!.focusedAuxiliaryPaneRole).toBe("inspector");
    act(() => root.render(createElement(Probe, { usesSplitView: false })));
    expect(latest!.focusedAuxiliaryPaneRole).toBeNull();
    act(() => root.render(createElement(Probe, { usesSplitView: true })));
    expect(latest!.focusedAuxiliaryPaneRole).toBeNull();

    // A screen-owned role survives the same round trip until its screen releases it.
    act(() => latest!.focusAuxiliaryPane("inspector", true));
    act(() => latest!.focusAuxiliaryPane("inspector", false));
    act(() => root.render(createElement(Probe, { usesSplitView: false })));
    expect(latest!.focusedAuxiliaryPaneRole).toBe("inspector");
    act(() => latest!.focusAuxiliaryPane(null, false));
    expect(latest!.focusedAuxiliaryPaneRole).toBeNull();
    act(() => root.unmount());
  });
});
