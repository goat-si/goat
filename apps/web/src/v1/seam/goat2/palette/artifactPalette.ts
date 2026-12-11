// Seam port for the command palette's Artifacts items: the lifted palette (command-palette/, a pinned split folder)
// reaches the GOAT 2 Artifacts studio and the open viewer's actions through this module only.
export { openArtifactsStudio } from "../../../../artifacts/navigation.ts";
export { getArtifactPaletteTarget, subscribeArtifactPaletteTarget, type ArtifactPaletteAction } from "../../../../artifacts/artifactPalette.ts";
