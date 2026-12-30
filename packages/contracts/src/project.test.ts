import * as Schema from "effect/Schema";
import { describe, expect, it } from "vite-plus/test";

import { ThreadId } from "./baseSchemas.ts";
import {
  ProjectListIgnoredFilesInput,
  ProjectReadFileError,
  ProjectReadFileInput,
  ProjectReadFileResult,
  ProjectSearchContentsError,
  ProjectSearchEntriesError,
  ProjectWriteFileError,
  ProjectWriteFileInput,
  ProjectWriteFileResult,
} from "./project.ts";

const decodeFileWrite = Schema.decodeSync(ProjectWriteFileInput);
const encodeFileWriteError = Schema.encodeSync(ProjectWriteFileError);
const decodeFileWriteError = Schema.decodeSync(ProjectWriteFileError);

describe("project file safety, redaction, whitespace paths, and legacy errors", () => {
  it("requires threadId on file writes and round-trips changed_on_disk/deleted_on_disk conflicts", () => {
    expect(() =>
      decodeFileWrite({ cwd: "/repo", relativePath: "file", contents: "text" } as never),
    ).toThrow();
    for (const failure of ["changed_on_disk", "deleted_on_disk"] as const) {
      const error = new ProjectWriteFileError({ cwd: "/repo", relativePath: "file", failure });
      expect(decodeFileWriteError(encodeFileWriteError(error)).failure).toBe(failure);
    }
  });

  it("keeps whitespace in file paths across read/write/error wire codecs", () => {
    const roundTrip = <S extends Schema.Codec<unknown, unknown>>(schema: S, value: S["Type"]) =>
      Schema.decodeUnknownSync(schema)(Schema.encodeSync(schema)(value));

    for (const relativePath of [" ", " report.txt", "report.txt\t"]) {
      const cwd = "/workspace";
      const resolvedPath = `${cwd}/${relativePath}`;
      expect(roundTrip(ProjectReadFileInput, { cwd, relativePath }).relativePath).toBe(
        relativePath,
      );
      expect(
        roundTrip(ProjectWriteFileInput, {
          threadId: ThreadId.make("thread-1"),
          cwd,
          relativePath,
          contents: "",
        }).relativePath,
      ).toBe(relativePath);
      expect(
        roundTrip(ProjectReadFileResult, {
          relativePath,
          contents: "",
          byteLength: 0,
          truncated: false,
        }).relativePath,
      ).toBe(relativePath);
      expect(roundTrip(ProjectWriteFileResult, { relativePath }).relativePath).toBe(relativePath);
      for (const FileError of [ProjectReadFileError, ProjectWriteFileError]) {
        const error = new FileError({
          cwd,
          relativePath,
          failure: "operation_failed",
          resolvedPath,
          operationPath: resolvedPath,
        });
        expect(roundTrip(FileError, error)).toMatchObject({
          relativePath,
          resolvedPath,
          operationPath: resolvedPath,
        });
      }
    }
  });

  it("keeps sensitive query text and cause details out of error messages and decodes legacy message-only errors", () => {
    const cause = new Error("sensitive platform detail");
    const searchError = new ProjectSearchEntriesError({
      cwd: "/workspace",
      queryLength: "authorization: Bearer secret-token".length,
      limit: 20,
      failure: "search_index_search_failed",
      normalizedCwd: "/workspace",
      detail: "index unavailable",
      cause,
    });
    expect(searchError.message).not.toContain(cause.message);
    expect(searchError).not.toHaveProperty("query");
    expect(searchError.message).not.toMatch(/Bearer|secret-token/);

    const contentError = new ProjectSearchContentsError({
      cwd: "/workspace",
      queryLength: 10,
      limit: 100,
      failure: "search_index_search_failed",
      cause,
    });
    expect(contentError.message).not.toContain(cause.message);
    expect(contentError).not.toHaveProperty("query");

    const legacySearch = Schema.decodeUnknownSync(ProjectSearchEntriesError)({
      _tag: "ProjectSearchEntriesError",
      message: "Legacy project search failure.",
      query: "legacy sensitive query",
    });
    expect(legacySearch.message).toBe("Legacy project search failure.");
    expect(legacySearch).not.toHaveProperty("query");

    const decodeIgnored = Schema.decodeUnknownSync(ProjectListIgnoredFilesInput);
    expect(() => decodeIgnored({ cwd: "/repo", query: "x".repeat(257) })).toThrow();
  });
});
