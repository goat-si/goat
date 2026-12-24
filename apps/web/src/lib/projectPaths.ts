export {
  appendBrowsePathSegment,
  findProjectByPath,
  getBrowseDirectoryPath,
  hasTrailingPathSeparator,
  inferProjectTitleFromPath,
  isUnsupportedWindowsProjectPath,
  resolveProjectPathForDispatch,
} from "@goat2/client/project-paths";
export {
  isExplicitRelativePath as isExplicitRelativeProjectPath,
  normalizeProjectPathForComparison,
} from "@goat2/client/path";
