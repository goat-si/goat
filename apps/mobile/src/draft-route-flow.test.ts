import { describe, expect, it } from "vite-plus/test";

import { draftRouteFlowProps } from "./draft-route-flow";
import {
  CommonActions,
  StackActions,
  rootStackApply as apply,
  rootStackStart as start,
} from "./draft-route-flow.test-support";

// #5610: New thread opens Choose project directly when no project is chosen yet, with no draft Thread route under it.
describe("draftRouteFlowProps", () => {
  it("marks the project picker opened straight from New thread, with no draft route", () => {
    const picking = apply(start(), CommonActions.navigate("NewTaskProject"));
    expect(draftRouteFlowProps(picking)).toMatchObject({ active: false, pickingProject: true });
    // Add project opens over the picker and comes back to it.
    const adding = apply(picking, StackActions.push("AddProject"));
    expect(draftRouteFlowProps(adding)).toMatchObject({ active: false, pickingProject: true });
    // Leaving the picker releases its catalog again.
    expect(draftRouteFlowProps(apply(picking, CommonActions.goBack()))).toMatchObject({
      active: false,
      pickingProject: false,
    });
  });

  it("keeps a draft Thread route active, with or without the picker over it", () => {
    const draft = apply(start(), CommonActions.navigate("Thread", { draft: { requestId: "request-1" } }));
    expect(draftRouteFlowProps(draft)).toMatchObject({ active: true, pickingProject: false });
    const picking = apply(draft, StackActions.push("NewTaskProject"));
    expect(draftRouteFlowProps(picking)).toMatchObject({ active: true, pickingProject: true });
  });

  it("does not mark other screens", () => {
    const settings = apply(start(), CommonActions.navigate("SettingsClientStorage"));
    expect(draftRouteFlowProps(settings)).toMatchObject({ active: false, pickingProject: false });
  });
});
