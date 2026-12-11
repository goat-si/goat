import { describe, expect, it } from "@effect/vitest";
import {
  FilesystemBrowseError,
  ProjectListEntriesError,
  ProjectReadFileError,
  ProjectSearchContentsError,
  ProjectSearchEntriesError,
  WS_METHODS,
} from "@goat2/contracts";
import * as Effect from "effect/Effect";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";
import {
  browseGoat2Directory,
  listGoat2WorkspaceEntries,
  readGoat2WorkspaceFile,
  registerGoat2WorkspaceMethods,
  searchGoat2WorkspaceContents,
  searchGoat2WorkspaceEntries,
} from "./workspaceMethods.ts";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;
const run = <A, E>(effect: Effect.Effect<A, E>) => Effect.runPromise(effect);
const scoped = <A, E>(
  fn: (host: ReturnType<typeof makeHostDouble>, wire: Wire) => Effect.Effect<A, E>,
  host = makeHostDouble(),
) =>
  Effect.scoped(
    Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      return yield* fn(host, wire);
    }),
  );

describe("GOAT 2 workspace methods", () => {
  it("routes a remote workspace listing to its owning machine", async () => {
    const host = makeHostDouble({
      command: () => ({ type: "command_result", ok: true, value: { workspaceListing: { entries: [], truncated: false } } }),
    });
    await run(scoped((_h, wire) => Effect.gen(function* () {
      yield* wire.hello;
      host.push({ type: "host_status", remotePanels: true });
      yield* listGoat2WorkspaceEntries(wire, { cwd: "/repo", threadId: "goat2-remote:node:thread" } as Parameters<typeof listGoat2WorkspaceEntries>[1] & { threadId: string });
    }), host));
    expect(host.sent.find((frame) => frame.type === "workspace_list_entries")).toMatchObject({
      threadId: "thread", machine: { nodeId: "node", name: "node" },
    });
  });

  it("routes remote file reads and both searches to the owner", async () => {
    const host = makeHostDouble({ command: (frame) => {
      if (frame.type === "workspace_read_file") return { type: "command_result", ok: true, value: { workspaceFile: { relativePath: "a", contents: "a", byteLength: 1, truncated: false } } };
      if (frame.type === "workspace_search_entries") return { type: "command_result", ok: true, value: { workspaceSearchEntries: { entries: [], truncated: false } } };
      return { type: "command_result", ok: true, value: { workspaceSearchContents: { matches: [], truncated: false } } };
    } });
    const threadId = "goat2-remote:node:thread";
    await run(scoped((_h, wire) => Effect.gen(function* () {
      yield* wire.hello;
      host.push({ type: "host_status", remotePanels: true });
      yield* readGoat2WorkspaceFile(wire, { cwd: "/repo", relativePath: "a", threadId });
      yield* searchGoat2WorkspaceEntries(wire, { cwd: "/repo", query: "a", limit: 10, threadId });
      yield* searchGoat2WorkspaceContents(wire, { cwd: "/repo", query: "a", limit: 10, caseSensitive: false, wholeWord: false, useRegex: false, threadId });
    }), host));
    for (const type of ["workspace_read_file", "workspace_search_entries", "workspace_search_contents"]) expect(host.sent.find((frame) => frame.type === type)).toMatchObject({ threadId: "thread", machine: { nodeId: "node", name: "node" } });
  });

  it("refuses remote files on an older paired host without emitting a listing", async () => {
    const host = makeHostDouble();
    const error = await run(scoped((_h, wire) => Effect.gen(function* () {
      yield* wire.hello;
      host.push({ type: "host_status" });
      return yield* Effect.flip(listGoat2WorkspaceEntries(wire, { cwd: "/repo", threadId: "goat2-remote:node:thread" }));
    }), host));
    expect(error.detail).toContain("Update GOAT 2");
    expect(host.sent.some((frame) => frame.type === "workspace_list_entries")).toBe(false);
  });

  it("lists workspace entries and maps refusals to ProjectListEntriesError", async () => {
    const host = makeHostDouble({
      command: (frame) => {
        if (frame.type !== "workspace_list_entries") return { type: "command_result", ok: true };
        if (frame.directoryPath === "missing") {
          return {
            type: "command_result",
            ok: false,
            error: { code: "not_found", reason: "workspace_root_not_found", message: "No such dir", retryable: false },
          };
        }
        return {
          type: "command_result",
          ok: true,
          value: {
            workspaceListing: {
              entries: [
                { path: "src/index.ts", kind: "file" },
                { path: "dist", kind: "directory", ignored: true },
              ],
              truncated: false,
            },
          },
        };
      },
    });
    const { ok, err, sent } = await run(
      scoped(
        (h, wire) =>
          Effect.gen(function* () {
            const ok = yield* listGoat2WorkspaceEntries(wire, { cwd: "/repo" });
            const err = yield* Effect.flip(
              listGoat2WorkspaceEntries(wire, { cwd: "/repo", directoryPath: "missing" }),
            );
            return { ok, err, sent: h.sent };
          }),
        host,
      ),
    );
    expect(sent[0]).toMatchObject({ type: "workspace_list_entries", cwd: "/repo", directoryPath: "" });
    expect(ok).toEqual({
      entries: [
        { path: "src/index.ts", kind: "file" },
        { path: "dist", kind: "directory", ignored: true },
      ],
      truncated: false,
    });
    expect(err).toBeInstanceOf(ProjectListEntriesError);
    expect(err.failure).toBe("workspace_root_not_found");
  });

  it("reads workspace files including textFormat and handles allowMissing / errors", async () => {
    const host = makeHostDouble({
      command: (frame) => {
        if (frame.type !== "workspace_read_file") return { type: "command_result", ok: true };
        if (frame.relativePath === "bin.dat") {
          return {
            type: "command_result",
            ok: false,
            error: { code: "invalid_request", reason: "binary_file", message: "Binary", retryable: false },
          };
        }
        return {
          type: "command_result",
          ok: true,
          value: {
            workspaceFile: {
              relativePath: frame.relativePath,
              contents: "hello\n",
              byteLength: 6,
              truncated: false,
              version: "v1",
              textFormat: { encoding: "utf-8", bom: false, lineEnding: "lf" },
              exists: true,
            },
          },
        };
      },
    });
    const { ok, err } = await run(
      scoped(
        (_h, wire) =>
          Effect.gen(function* () {
            const ok = yield* readGoat2WorkspaceFile(wire, {
              cwd: "/repo",
              relativePath: "README.md",
              allowMissing: true,
            });
            const err = yield* Effect.flip(
              readGoat2WorkspaceFile(wire, { cwd: "/repo", relativePath: "bin.dat" }),
            );
            return { ok, err };
          }),
        host,
      ),
    );
    expect(ok).toEqual({
      relativePath: "README.md",
      contents: "hello\n",
      byteLength: 6,
      truncated: false,
      version: "v1",
      textFormat: { encoding: "utf-8", bom: false, lineEnding: "lf" },
      exists: true,
    });
    expect(err).toBeInstanceOf(ProjectReadFileError);
    expect(err.failure).toBe("binary_file");
  });

  it("searches workspace entries and contents and browses directories", async () => {
    const host = makeHostDouble({
      command: (frame) => {
        if (frame.type === "workspace_search_entries") {
          return {
            type: "command_result",
            ok: true,
            value: {
              workspaceSearchEntries: {
                entries: [{ path: "src/app.ts", kind: "file" }],
                truncated: false,
              },
            },
          };
        }
        if (frame.type === "workspace_search_contents") {
          return {
            type: "command_result",
            ok: true,
            value: {
              workspaceSearchContents: {
                matches: [
                  { path: "src/app.ts", lineNumber: 3, lineContent: "const x = 1;", matchRanges: [{ start: 6, end: 7 }] },
                ],
                truncated: false,
              },
            },
          };
        }
        if (frame.type === "browse_directory") {
          return {
            type: "command_result",
            ok: true,
            value: {
              directoryBrowse: {
                parentPath: "/Users/jun",
                entries: [{ name: "repo", fullPath: "/Users/jun/repo" }],
              },
            },
          };
        }
        return { type: "command_result", ok: true };
      },
    });
    const { entries, contents, browse } = await run(
      scoped(
        (_h, wire) =>
          Effect.gen(function* () {
            const entries = yield* searchGoat2WorkspaceEntries(wire, {
              cwd: "/repo",
              query: "app",
              limit: 20,
              kind: "file",
            });
            const contents = yield* searchGoat2WorkspaceContents(wire, {
              cwd: "/repo",
              query: "x",
              limit: 50,
              caseSensitive: false,
              wholeWord: false,
              useRegex: false,
            });
            const browse = yield* browseGoat2Directory(wire, { partialPath: "~/re" });
            return { entries, contents, browse };
          }),
        host,
      ),
    );
    expect(entries).toEqual({ entries: [{ path: "src/app.ts", kind: "file" }], truncated: false });
    expect(contents).toEqual({
      matches: [{ path: "src/app.ts", lineNumber: 3, lineContent: "const x = 1;", matchRanges: [{ start: 6, end: 7 }] }],
      truncated: false,
    });
    expect(browse).toEqual({
      parentPath: "/Users/jun",
      entries: [{ name: "repo", fullPath: "/Users/jun/repo" }],
    });
  });

  it("maps search and browse errors cleanly and never registers projectsWriteFile", async () => {
    const methods = registerGoat2WorkspaceMethods();
    expect(Object.keys(methods)).toContain(WS_METHODS.projectsListEntries);
    expect(Object.keys(methods)).toContain(WS_METHODS.projectsReadFile);
    expect(Object.keys(methods)).toContain(WS_METHODS.projectsSearchEntries);
    expect(Object.keys(methods)).toContain(WS_METHODS.projectsSearchContents);
    expect(Object.keys(methods)).toContain(WS_METHODS.filesystemBrowse);
    expect(Object.keys(methods)).not.toContain(WS_METHODS.projectsWriteFile);

    const host = makeHostDouble({
      command: () => ({
        type: "command_result",
        ok: false,
        error: { code: "not_found", reason: "read_directory_failed", message: "Missing", retryable: false },
      }),
    });
    const [e1, e2, e3] = await run(
      scoped(
        (_h, wire) =>
          Effect.all([
            Effect.flip(searchGoat2WorkspaceEntries(wire, { cwd: "/x", query: "a", limit: 10 })),
            Effect.flip(
              searchGoat2WorkspaceContents(wire, {
                cwd: "/x",
                query: "a",
                limit: 10,
                caseSensitive: false,
                wholeWord: false,
                useRegex: false,
              }),
            ),
            Effect.flip(browseGoat2Directory(wire, { partialPath: "/nope" })),
          ]),
        host,
      ),
    );
    expect(e1).toBeInstanceOf(ProjectSearchEntriesError);
    expect(e2).toBeInstanceOf(ProjectSearchContentsError);
    expect(e3).toBeInstanceOf(FilesystemBrowseError);
    expect(e3.pathMissing).toBe(true);
  });

  it("reads outside-repo host files, reports path_not_file for outside-repo folders, and preserves not_found/permission/too_large error fidelity", async () => {
    const outsideFolder = "/Users/jun/.codex/skills/aside-jun";
    const outsideFile = `${outsideFolder}/SKILL.md`;
    const host = makeHostDouble({
      command: (frame) => {
        if (frame.type !== "workspace_read_file") return { type: "command_result", ok: true };
        if (frame.relativePath === outsideFile) {
          return {
            type: "command_result",
            ok: true,
            value: {
              workspaceFile: {
                relativePath: outsideFile,
                contents: "# Aside Skill\n",
                byteLength: 14,
                truncated: false,
              },
            },
          };
        }
        if (frame.relativePath === outsideFolder) {
          return {
            type: "command_result",
            ok: false,
            error: {
              code: "failed_precondition",
              reason: "path_not_file",
              message: "The path is not a file.",
              retryable: false,
            },
          };
        }
        if (frame.relativePath === "/Users/jun/missing.md") {
          return {
            type: "command_result",
            ok: false,
            error: {
              code: "not_found",
              reason: "not_found",
              message: "File not found.",
              retryable: false,
            },
          };
        }
        if (frame.relativePath === "/etc/restricted.key") {
          return {
            type: "command_result",
            ok: false,
            error: {
              code: "permission_denied",
              reason: "permission_denied",
              message: "Permission denied.",
              retryable: false,
            },
          };
        }
        return {
          type: "command_result",
          ok: false,
          error: {
            code: "invalid_request",
            reason: "payload_too_large",
            message: "File too large.",
            retryable: false,
          },
        };
      },
    });

    const out = await run(
      scoped(
        (_h, wire) =>
          Effect.gen(function* () {
            yield* wire.hello;
            host.push({ type: "host_status", remotePanels: true });
            const fileOk = yield* readGoat2WorkspaceFile(wire, {
              cwd: "/Users/jun/Developer/goat2",
              relativePath: outsideFile,
              threadId: "goat2-remote:studio:t-1",
            });
            const folderErr = yield* Effect.flip(
              readGoat2WorkspaceFile(wire, {
                cwd: "/Users/jun/Developer/goat2",
                relativePath: outsideFolder,
              }),
            );
            const missingErr = yield* Effect.flip(
              readGoat2WorkspaceFile(wire, {
                cwd: "/Users/jun/Developer/goat2",
                relativePath: "/Users/jun/missing.md",
              }),
            );
            const permErr = yield* Effect.flip(
              readGoat2WorkspaceFile(wire, {
                cwd: "/Users/jun/Developer/goat2",
                relativePath: "/etc/restricted.key",
              }),
            );
            const largeErr = yield* Effect.flip(
              readGoat2WorkspaceFile(wire, {
                cwd: "/Users/jun/Developer/goat2",
                relativePath: "/tmp/huge.log",
              }),
            );
            return { fileOk, folderErr, missingErr, permErr, largeErr };
          }),
        host,
      ),
    );

    expect(out.fileOk.contents).toBe("# Aside Skill\n");
    expect(host.sent.find((f) => f.type === "workspace_read_file")).toMatchObject({
      relativePath: outsideFile,
      threadId: "t-1",
      machine: { nodeId: "studio", name: "studio" },
    });
    expect(out.folderErr).toBeInstanceOf(ProjectReadFileError);
    expect(out.folderErr.failure).toBe("path_not_file");
    expect(out.missingErr).toBeInstanceOf(ProjectReadFileError);
    expect(out.missingErr.failure).toBe("deleted_on_disk");
    expect(out.permErr).toBeInstanceOf(ProjectReadFileError);
    expect(out.largeErr).toBeInstanceOf(ProjectReadFileError);
  });
});
