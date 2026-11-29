import { scopeThreadRef } from "@goat/client-runtime/environment";
import { ThreadId } from "@goat/contracts";
import { beforeEach, expect, it } from "vitest";
import { selectThreadRightPanelState, useRightPanelStore } from "../../../rightPanelStore";
import { selectThreadTerminalUiState, useTerminalUiStateStore } from "../../../terminalUiStateStore";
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
