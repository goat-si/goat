// Stage Mode (Part 15 P15-4): an L3 feature. Other code imports it only through this barrel, and only lazily
// (apps/web/entryIsolation.ts keeps it out of the entry chunk).
export { StageRail } from "./StageRail.tsx";
export { StageViewport, type StageViewportProps } from "./StageViewport.tsx";
export { pickStageSurface, stageActionRows, stageDeviceOwnership, stageKeystroke } from "./stageModel.ts";
export type {
  StageActionRow,
  StageCopy,
  StageHudState,
  StageIcons,
  StagePlanStep,
  StageSurface,
  StageSurfaceStatus,
} from "./stageTypes.ts";
