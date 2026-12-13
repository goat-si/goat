import { beforeEach, describe, expect, it } from "vitest";
import { uiStateActions, useUiStateStore } from "./uiStateStore.ts";

describe("uiStateStore static actions (H-21)", () => {
  beforeEach(() => {
    useUiStateStore.setState({
      threadLastVisitedAtById: {},
      threadChangedFilesExpandedById: {},
      projectOrder: [],
    });
  });

  it("exposes a frozen static actions object invariant across state updates", () => {
    expect(Object.isFrozen(uiStateActions)).toBe(true);
    const ref = uiStateActions;

    uiStateActions.markThreadVisited("env:t1", "2026-12-13T10:00:00Z");
    expect(useUiStateStore.getState().threadLastVisitedAtById["env:t1"]).toBe("2026-12-13T10:00:00Z");
    expect(uiStateActions).toBe(ref);

    // Older or invalid timestamps do not regress stored visit time or replace the map reference.
    const mapAfterFirst = useUiStateStore.getState().threadLastVisitedAtById;
    uiStateActions.markThreadVisited("env:t1", "2026-12-13T09:00:00Z");
    uiStateActions.markThreadVisited("env:t1", "not-a-date");
    expect(useUiStateStore.getState().threadLastVisitedAtById).toBe(mapAfterFirst);

    // Newer timestamp advances cleanly and updates only the target key.
    uiStateActions.markThreadVisited("env:t1", "2026-12-13T11:00:00Z");
    expect(useUiStateStore.getState().threadLastVisitedAtById["env:t1"]).toBe("2026-12-13T11:00:00Z");

    uiStateActions.setThreadChangedFilesExpanded("t1", "turn-1", true);
    expect(useUiStateStore.getState().threadChangedFilesExpandedById["t1"]?.["turn-1"]).toBe(true);
  });
});
