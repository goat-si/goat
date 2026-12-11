import { scopeThreadRef } from "~/runtime-overrides/client-runtime/environment/index.ts";
import { ThreadId } from "@goat2/contracts";
import { beforeEach, expect, it } from "vitest";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore";
import { selectThreadTerminalUiState, useTerminalUiStateStore } from "../terminalUiStateStore";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { moveDrawerTerminalToPanel, movePanelTerminalToDrawer } from "./terminalMove";

// Final review of a771557f, finding 3: moving the drawer's last terminal to a tab keeps the person's drawer height.

const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t-move-height"));
const layout = () => selectThreadTerminalUiState(useTerminalUiStateStore.getState().terminalUiStateByThreadKey, ref);

beforeEach(() => {
  useTerminalUiStateStore.setState({ terminalUiStateByThreadKey: {}, suppressedTerminalIdsByThreadKey: {} });
  useRightPanelStore.setState({ byThreadKey: {} });
});

it("keeps the drawer height when its last terminal moves to a tab and back", () => {
  const store = useTerminalUiStateStore.getState();
  store.newTerminal(ref, "t1");
  store.setTerminalOpen(ref, true);
  store.setTerminalHeight(ref, 412);
  expect(layout().terminalHeight).toBe(412);

  moveDrawerTerminalToPanel(ref, "t1");
  expect(layout().terminalIds).toEqual([]);
  expect(layout().terminalHeight).toBe(412);
  const surface = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).surfaces[0]!;
  expect(surface).toMatchObject({ kind: "terminal", terminalIds: ["t1"] });

  movePanelTerminalToDrawer(ref, surface.id, "t1");
  expect(layout()).toMatchObject({ terminalIds: ["t1"], terminalHeight: 412 });
});

// S13 follow-up 4: a pane moved back from its tab rejoins the split it came from.
const panelSurfaceId = () => selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).surfaces[0]!.id;

it("moves a split pane back into its own split, after the pane it followed, in the split's direction", () => {
  const store = useTerminalUiStateStore.getState();
  store.newTerminal(ref, "t1");
  store.splitTerminalVertical(ref, "t2");
  store.splitTerminalVertical(ref, "t3");
  store.newTerminal(ref, "t9");
  const splitId = layout().terminalGroups[0]!.id;
  expect(layout().terminalGroups[0]).toMatchObject({ terminalIds: ["t1", "t2", "t3"], splitDirection: "vertical" });

  moveDrawerTerminalToPanel(ref, "t2");
  expect(layout().terminalGroups.map((group) => group.terminalIds)).toEqual([["t1", "t3"], ["t9"]]);
  movePanelTerminalToDrawer(ref, panelSurfaceId(), "t2");
  expect(layout().terminalGroups).toEqual([
    { id: splitId, terminalIds: ["t1", "t2", "t3"], splitDirection: "vertical" },
    expect.objectContaining({ terminalIds: ["t9"] }),
  ]);
  expect(layout()).toMatchObject({ activeTerminalId: "t2", activeTerminalGroupId: splitId, terminalOpen: true });
});

it("moves a pane back as its own group when its split is gone or a single terminal moved", () => {
  const store = useTerminalUiStateStore.getState();
  store.newTerminal(ref, "t1");
  store.splitTerminal(ref, "t2");
  store.newTerminal(ref, "t5");
  moveDrawerTerminalToPanel(ref, "t2");
  store.closeTerminal(ref, "t1");
  movePanelTerminalToDrawer(ref, panelSurfaceId(), "t2");
  expect(layout().terminalGroups.map((group) => group.terminalIds)).toEqual([["t5"], ["t2"]]);

  moveDrawerTerminalToPanel(ref, "t5");
  movePanelTerminalToDrawer(ref, panelSurfaceId(), "t5");
  expect(layout().terminalGroups.map((group) => group.terminalIds)).toEqual([["t2"], ["t5"]]);
});
