import { assert, it as effectIt } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import { describe, expect, it } from "vite-plus/test";

import { OrchestrationProjectShell } from "./orchestrationProject.ts";

import {
  ProjectListEntriesInput,
  ProjectListEntriesResult,
  ProjectListIgnoredFilesInput,
  ProjectFaviconPath,
  ReceivedProjectIcon,
  StoredProjectIcon,
  ProjectReadFileError,
  ProjectReadFileInput,
  ProjectReadFileResult,
  ProjectCreatePayload,
  ProjectUpdatePayload,
  ProjectMutation,
  ProjectSearchContentsError,
  ProjectSearchEntriesError,
  ProjectWriteFileError,
  ProjectWriteFileInput,
  ProjectWriteFileResult,
} from "./project.ts";

const decodeProjectCreatePayload = Schema.decodeUnknownSync(ProjectCreatePayload);
const decodeProjectUpdatePayload = Schema.decodeUnknownSync(ProjectUpdatePayload);
const decodeProjectMutation = Schema.decodeUnknownSync(ProjectMutation);
const decodeProjectReadFileInput = Schema.decodeUnknownSync(ProjectReadFileInput);
const decodeProjectWriteFileInput = Schema.decodeUnknownSync(ProjectWriteFileInput);

const decodeFileRead = Schema.decodeSync(ProjectReadFileResult);
const decodeFileWrite = Schema.decodeSync(ProjectWriteFileInput);
const encodeFileWriteError = Schema.encodeSync(ProjectWriteFileError);
const decodeFileWriteError = Schema.decodeSync(ProjectWriteFileError);

describe("guarded file contracts", () => {
  it("accepts old reads and writes without guarded-save metadata", () => {
    expect(
      decodeFileRead({
        relativePath: "file",
        contents: "text",
        byteLength: 4,
        truncated: false,
      }),
    ).toEqual({ relativePath: "file", contents: "text", byteLength: 4, truncated: false });
    expect(
      decodeFileWrite({
        cwd: "/repo",
        relativePath: "file",
        contents: "text",
      }),
    ).toEqual({ cwd: "/repo", relativePath: "file", contents: "text" });
  });
  it.each(["changed_on_disk", "deleted_on_disk"] as const)(
    "round-trips typed %s failures over the wire",
    (failure) => {
      const error = new ProjectWriteFileError({ cwd: "/repo", relativePath: "file", failure });
      const encoded = encodeFileWriteError(error);
      expect(decodeFileWriteError(encoded).failure).toBe(failure);
    },
  );
});

describe("project RPC errors", () => {
  it("accepts deeply nested file paths longer than 512 characters", () => {
    const relativePath = ["a".repeat(200), "b".repeat(200), "c".repeat(110), "demo.txt"].join("/");
    expect(relativePath).toHaveLength(521);
    const cwd = "/workspace";
    expect(decodeProjectReadFileInput({ cwd, relativePath })).toEqual({
      cwd,
      relativePath,
    });
    expect(decodeProjectWriteFileInput({ cwd, relativePath, contents: "edited" })).toEqual({
      cwd,
      relativePath,
      contents: "edited",
    });
  });

  it("keeps whitespace in file paths across the wire", () => {
    const roundTrip = <S extends Schema.Codec<unknown, unknown>>(schema: S, value: S["Type"]) =>
      Schema.decodeUnknownSync(schema)(Schema.encodeSync(schema)(value));

    for (const relativePath of [" ", " report.txt", "report.txt\t"]) {
      const cwd = "/workspace";
      const resolvedPath = `${cwd}/${relativePath}`;
      expect(roundTrip(ProjectReadFileInput, { cwd, relativePath }).relativePath).toBe(
        relativePath,
      );
      expect(
        roundTrip(ProjectWriteFileInput, { cwd, relativePath, contents: "" }).relativePath,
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

  it("derives stable messages from structured request context while retaining causes", () => {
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
    const readError = new ProjectReadFileError({
      cwd: "/workspace",
      relativePath: "src/index.ts",
      failure: "operation_failed",
      operation: "read",
      operationPath: "/workspace/src/index.ts",
      resolvedPath: "/workspace/src/index.ts",
      cause,
    });

    expect(searchError.message).toBe("Failed to search workspace entries in '/workspace'.");
    expect(searchError.message).not.toContain(cause.message);
    expect(searchError.normalizedCwd).toBe("/workspace");
    expect(searchError.queryLength).toBe("authorization: Bearer secret-token".length);
    expect(searchError).not.toHaveProperty("query");
    expect(searchError.message).not.toMatch(/Bearer|secret-token/);
    expect(searchError.cause).toBe(cause);
    expect(readError.message).toBe("Failed to read workspace file 'src/index.ts' in '/workspace'.");
    expect(readError.message).not.toContain(cause.message);
    expect(readError.cause).toBe(cause);

    const contentSearchError = new ProjectSearchContentsError({
      cwd: "/workspace",
      queryLength: "authorization: Bearer secret-token".length,
      limit: 100,
      failure: "search_index_search_failed",
      cause,
    });
    expect(contentSearchError.message).toBe("Failed to search workspace contents in '/workspace'.");
    expect(contentSearchError.message).not.toContain(cause.message);
    expect(contentSearchError).not.toHaveProperty("query");
    expect(contentSearchError.cause).toBe(cause);
  });

  it("decodes legacy message-only errors during rolling upgrades", () => {
    const decodeSearchError = Schema.decodeUnknownSync(ProjectSearchEntriesError);
    const decodeWriteError = Schema.decodeUnknownSync(ProjectWriteFileError);

    const searchError = decodeSearchError({
      _tag: "ProjectSearchEntriesError",
      message: "Legacy project search failure.",
      query: "legacy sensitive query",
    });
    const writeError = decodeWriteError({
      _tag: "ProjectWriteFileError",
      message: "Legacy project write failure.",
    });

    expect(searchError.message).toBe("Legacy project search failure.");
    expect(searchError.cwd).toBeUndefined();
    expect(searchError.queryLength).toBeUndefined();
    expect(searchError).not.toHaveProperty("query");
    expect(searchError.failure).toBeUndefined();
    expect(writeError.message).toBe("Legacy project write failure.");
    expect(writeError.relativePath).toBeUndefined();
    expect(writeError.failure).toBeUndefined();
  });
});

describe("shared project payloads", () => {
  it("preserves omitted, false, and null values through RPC envelopes", () => {
    const create = decodeProjectCreatePayload({
      title: " Example ",
      workspaceRoot: "/workspace",
      createWorkspaceRootIfMissing: false,
    });
    const update = decodeProjectUpdatePayload({
      autoPull: false,
      defaultModelSelection: null,
      faviconPath: null,
    });
    const envelope = { commandId: "command", projectId: "project" };
    expect(decodeProjectMutation({ type: "project.create", ...envelope, ...create })).toEqual({
      type: "project.create",
      ...envelope,
      title: "Example",
      workspaceRoot: "/workspace",
      createWorkspaceRootIfMissing: false,
    });
    expect(decodeProjectMutation({ type: "project.update", ...envelope, ...update })).toEqual({
      type: "project.update",
      ...envelope,
      autoPull: false,
      defaultModelSelection: null,
      faviconPath: null,
    });
    expect(Object.hasOwn(create, "scripts")).toBe(false);
    expect(Object.hasOwn(update, "title")).toBe(false);
    expect(
      decodeProjectMutation({ type: "project.update", ...envelope, title: undefined }),
    ).toHaveProperty("title", undefined);
  });
});

const decodeFaviconPath = Schema.decodeUnknownEffect(ProjectFaviconPath);

effectIt.effect("project favicon paths accept only supported image files", () =>
  Effect.gen(function* () {
    assert.strictEqual(yield* decodeFaviconPath("brand/icon.svg"), "brand/icon.svg");
    assert.strictEqual(
      yield* decodeFaviconPath("Resources/AppIcon.icns"),
      "Resources/AppIcon.icns",
    );
    assert.strictEqual((yield* Effect.exit(decodeFaviconPath(".env")))._tag, "Failure");
  }),
);

const decodeStoredIcon = Schema.decodeUnknownEffect(StoredProjectIcon);
const decodeReceivedIcon = Schema.decodeUnknownEffect(ReceivedProjectIcon);
const decodeProjectShell = Schema.decodeUnknownEffect(OrchestrationProjectShell);

effectIt.effect("reads monograms stored in the pre-v2 fallback shape", () =>
  Effect.gen(function* () {
    const monogram = { kind: "monogram", text: "T3", color: "violet" } as const;
    const fallback = { kind: "lucide", name: "folder-code", color: "violet" } as const;
    for (const legacy of [
      { ...fallback, monogramText: "T3" },
      { ...fallback, monogram: "T3" },
    ]) {
      assert.deepEqual(yield* decodeStoredIcon(legacy), monogram);
      assert.deepEqual(yield* decodeReceivedIcon(legacy), monogram);
    }
  }),
);

effectIt.effect("an icon kind from a newer server shows the default icon", () =>
  Effect.gen(function* () {
    assert.isNull(yield* decodeReceivedIcon({ kind: "image", url: "https://example.com/a.png" }));
    const shell = yield* decodeProjectShell({
      id: "project-1",
      title: "Project",
      workspaceRoot: "/tmp/project",
      defaultModelSelection: null,
      scripts: [],
      projectIcon: { kind: "image", url: "https://example.com/a.png" },
      createdAt: "2026-01-01T00:00:00.000Z",
      updatedAt: "2026-01-01T00:00:00.000Z",
    });
    assert.isNull(shell.projectIcon);
    const broken = yield* Effect.exit(decodeReceivedIcon({ kind: "emoji" }));
    assert.strictEqual(broken._tag, "Failure");
  }),
);

const { hasCustomTitle: _newField, ...olderShellFields } = OrchestrationProjectShell.fields;
const decodeOlderProjectShell = Schema.decodeUnknownEffect(Schema.Struct(olderShellFields));

effectIt.effect("a project shell decodes with or without hasCustomTitle across versions", () =>
  Effect.gen(function* () {
    const fromOlderServer = {
      id: "project-1",
      title: "Project",
      workspaceRoot: "/tmp/project",
      defaultModelSelection: null,
      scripts: [],
      createdAt: "2026-01-01T00:00:00.000Z",
      updatedAt: "2026-01-01T00:00:00.000Z",
    };
    assert.isUndefined((yield* decodeProjectShell(fromOlderServer)).hasCustomTitle);
    const fromNewerServer = { ...fromOlderServer, hasCustomTitle: true };
    assert.isTrue((yield* decodeProjectShell(fromNewerServer)).hasCustomTitle);
    // An older client's shell has no such field and drops it.
    assert.notProperty(yield* decodeOlderProjectShell(fromNewerServer), "hasCustomTitle");
  }),
);

it("keeps ignored-file listing compatible with old clients and bounds search", () => {
  const decode = Schema.decodeUnknownSync(ProjectListIgnoredFilesInput);
  expect(decode({ cwd: "/repo" })).toEqual({ cwd: "/repo" });
  expect(decode({ cwd: "/repo", query: "config" })).toEqual({ cwd: "/repo", query: "config" });
  expect(() => decode({ cwd: "/repo", query: "x".repeat(257) })).toThrow();
});

it("keeps trailing spaces in listed directory and entry paths on the wire", () => {
  const decodeInput = Schema.decodeUnknownSync(ProjectListEntriesInput);
  const encodeResult = Schema.encodeSync(ProjectListEntriesResult);
  expect(decodeInput({ cwd: "/repo", directoryPath: "dir " })).toEqual({
    cwd: "/repo",
    directoryPath: "dir ",
  });
  expect(
    encodeResult({
      entries: [{ path: "dir /notes ", kind: "file" }],
      truncated: false,
    }),
  ).toEqual({
    entries: [{ path: "dir /notes ", kind: "file" }],
    truncated: false,
  });
});
