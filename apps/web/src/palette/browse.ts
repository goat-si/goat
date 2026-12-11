// Palette folder browser helpers: the request path and the error worth showing for a listing.

export function browseRequestPath(directoryPath: string, filterQuery: string, truncated: boolean): string {
  return truncated && filterQuery ? `${directoryPath}${filterQuery}` : directoryPath;
}

export function browseErrorMessage(error: { code?: string; reason?: string; message: string }): string | null {
  return error.code === 'not_found' && error.reason === 'path_missing' ? null : error.message;
}

// The verbatim copies of v1's browse filter and Tab completion became @goat2/client's single copy (Cut 2B).
export { filterFilesystemBrowseEntries, getFilesystemBrowseTabCompletion } from "@goat2/client/filesystem-browse";
