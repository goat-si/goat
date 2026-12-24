// GOAT Artifacts P1-D (docs/design/artifacts-p1d.md): the shell's view of durable artifacts. The controller (one
// subscribe_artifacts per machine scope, paged artifact_list reads or one artifact_get per held record, kept current
// from artifact_updated, resync on artifacts_resync) lives in @goat2/client (artifactsFeed.ts, Part 3 slice 5A) so Web
// and Mobile share it; this module keeps the Web import path.
export {
  ArtifactsFeedController,
  EMPTY_ARTIFACT_RECORD,
  EMPTY_ARTIFACTS_FEED,
  artifactsScopeKey,
  type ArtifactGetRequest,
  type ArtifactListRequest,
  type ArtifactRecordView,
  type ArtifactsFeed,
  type ArtifactsScopeList,
  type ArtifactsScopeStatus,
} from "@goat2/client";
