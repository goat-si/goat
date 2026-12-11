import { ProjectReadFileError } from "@goat2/contracts";
import { formatWorkspaceFileReadError as formatError } from "@goat2/client/workspace-file-read";

export * from "@goat2/client/workspace-file-read";

export function formatWorkspaceFileReadError(error: unknown): string {
  return formatError(error, { readFileError: error instanceof ProjectReadFileError });
}
