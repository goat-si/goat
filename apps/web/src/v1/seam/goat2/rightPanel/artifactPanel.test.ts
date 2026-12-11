// Artifacts page: a plain click replaces the open artifact in place; only an explicit new-tab open adds a tab.
import { beforeEach, describe, expect, it } from "vitest";
import { selectThreadRightPanelState, useRightPanelStore } from "../../../rightPanelStore.ts";
import { openArtifactInThreadPanel, replaceArtifactInThreadPanel } from "./artifactPanel.ts";
import { rightPanelThreadRef } from "./rightPanelControls.ts";

const PAGE = "goat2-artifacts-page-test";
const tab = (artifactId: string) => ({ artifactId, machine: null, title: artifactId });
const surfaces = () => selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, rightPanelThreadRef(PAGE));
const artifactIds = () => surfaces().surfaces.flatMap((s) => (s.kind === "artifact" ? [s.artifactId] : []));
const activeArtifact = () => {
  const state = surfaces();
  const active = state.surfaces.find((s) => s.id === state.activeSurfaceId);
  return active?.kind === "artifact" ? active.artifactId : null;
};

describe("replaceArtifactInThreadPanel", () => {
  beforeEach(() => {
    useRightPanelStore.setState({ byThreadKey: {}, threadPanelVisibilityByThreadKey: {} });
  });

  it("opens the first artifact as a tab", () => {
    replaceArtifactInThreadPanel(PAGE, tab("a"));
    expect(artifactIds()).toEqual(["a"]);
    expect(activeArtifact()).toBe("a");
  });

  it("replaces the active artifact in its place instead of adding a tab", () => {
    openArtifactInThreadPanel(PAGE, tab("a"));
    openArtifactInThreadPanel(PAGE, tab("b"));
    openArtifactInThreadPanel(PAGE, tab("c"));
    useRightPanelStore.getState().activateSurface(rightPanelThreadRef(PAGE), surfaces().surfaces[1]!.id);
    replaceArtifactInThreadPanel(PAGE, tab("d"));
    expect(artifactIds()).toEqual(["a", "d", "c"]);
    expect(activeArtifact()).toBe("d");
  });

  it("switches to an artifact that is already open instead of duplicating or closing anything", () => {
    openArtifactInThreadPanel(PAGE, tab("a"));
    openArtifactInThreadPanel(PAGE, tab("b"));
    replaceArtifactInThreadPanel(PAGE, tab("a"));
    expect(artifactIds()).toEqual(["a", "b"]);
    expect(activeArtifact()).toBe("a");
  });
});
