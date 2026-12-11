import { describe, expect, it } from "vite-plus/test";

import { auxiliaryPaneFocusAfterLayout, type AuxiliaryPaneFocus } from "./auxiliary-pane-focus";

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
});
