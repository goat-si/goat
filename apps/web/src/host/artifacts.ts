// GOAT Artifacts P1-D (docs/design/artifacts-p1d.md): the shell's view of durable artifacts. The controller (one
// subscribe_artifacts per machine scope; paged artifact_list reads, one artifact_get per held record or one filtered
// page at a time per window, kept current from artifact_updated; resync on artifacts_resync) lives in @goat2/client
// (artifactsFeed.ts, Part 3 slice 5A) so Web and Mobile share it; this module keeps the Web import path.
export {
  ArtifactsFeedController,
  ARTIFACT_LIBRARY_PROJECT_FACETS,
  ARTIFACT_LIBRARY_VIEWS,
  EMPTY_ARTIFACT_RECORD,
  EMPTY_ARTIFACT_WINDOW,
  EMPTY_ARTIFACTS_FEED,
  artifactsScopeKey,
  browseArtifacts,
  isArtifactLibraryOutdated,
  libraryFilterKey,
  libraryOrder,
  librarySource,
  libraryTime,
  servesArtifactLibrary,
  threadArtifactSource,
  type ArtifactFacetsView,
  type ArtifactGetRequest,
  type ArtifactLibraryFilter,
  type ArtifactLibrarySearchIn,
  type ArtifactLibrarySort,
  type ArtifactLibraryView,
  type ArtifactListRequest,
  type ArtifactPageSource,
  type ArtifactRecordView,
  type ArtifactWindowView,
  type ArtifactsFeed,
  type ArtifactsScopeList,
  type ArtifactsScopeStatus,
} from "@goat2/client";
