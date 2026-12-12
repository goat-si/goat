import { GOAT2_NEW_FOLDER_METHODS } from "@goat2/client/new-folder";
import { Effect } from "effect";
import { describe, expect, it } from "vite-plus/test";

import { goat2Methods } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { Goat2CommandError, makeGoat2Wire, scopeRemoteThreadCommand } from "./wire.ts";
import { createGoat2Directory, createGoat2WorkspaceDirectory } from "./workspaceMethods.ts";

const GOAT2_WORKSPACE_CREATE_DIRECTORY_METHOD = GOAT2_NEW_FOLDER_METHODS.workspaceCreateDirectory;
const GOAT2_CREATE_DIRECTORY_METHOD = GOAT2_NEW_FOLDER_METHODS.createDirectory;

type HostDouble = ReturnType<typeof makeHostDouble>;
type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

const withWire = <A, E>(host: HostDouble, use: (wire: Wire) => Effect.Effect<A, E>) =>
  Effect.runPromise(Effect.scoped(Effect.flatMap(makeGoat2Wire(host.socket), use)));

const refusal = (reason: string, message: string) =>
  ({
    type: "command_result",
    ok: false,
    error: {
      code: reason === "already_exists" ? ("conflict" as const) : ("invalid_request" as const),
      reason,
      message,
      retryable: false,
    },
  }) as const;

describe("goat2 New folder methods (#5382)", () => {
  it("makes a workspace folder (a/b nests) and answers the host's relative path", async () => {
    const host = makeHostDouble({
      command: (frame) =>
        frame.type === "workspace_create_directory"
          ? { type: "command_result", ok: true, value: { workspaceDirectoryCreated: { relativePath: "src/a/b" } } }
          : undefined,
    });
    const made = await withWire(host, (wire) =>
      createGoat2WorkspaceDirectory(wire, { cwd: "/repo", threadId: "thr-1", relativePath: "src/a/b/" }),
    );
    expect(made).toEqual({ relativePath: "src/a/b" });
    const sent = host.sent.filter((frame) => frame.type === "workspace_create_directory");
    expect(sent).toHaveLength(1);
    expect(sent[0]).toMatchObject({ cwd: "/repo", threadId: "thr-1", relativePath: "src/a/b/" });
    expect(Object.keys(sent[0] ?? {}).sort()).toEqual(["clientRequestId", "cwd", "relativePath", "reqId", "threadId", "type"]);
  });

  it.each([
    ["invalid_name", "a/../b"],
    ["already_exists", "src"],
    ["workspace_path_outside_root", "../outside"],
  ])("passes the host's %s refusal through unchanged", async (reason, relativePath) => {
    const host = makeHostDouble({ command: () => refusal(reason, `refused: ${reason}`) });
    const error = await withWire(host, (wire) =>
      Effect.flip(createGoat2WorkspaceDirectory(wire, { cwd: "/repo", threadId: "thr-1", relativePath })),
    );
    expect(error).toBeInstanceOf(Goat2CommandError);
    expect(error).toMatchObject({ reason, message: `refused: ${reason}` });
  });

  it("fails when the host answers without the folder it made", async () => {
    const host = makeHostDouble({ command: () => ({ type: "command_result", ok: true, value: {} }) });
    const error = await withWire(host, (wire) =>
      Effect.flip(createGoat2WorkspaceDirectory(wire, { cwd: "/repo", threadId: "thr-1", relativePath: "x" })),
    );
    expect(error).toBeInstanceOf(Error);
    expect(String((error as Error).message)).toMatch(/workspaceDirectoryCreated/);
  });

  it("routes a remote thread's New folder to its machine only when the paired host forwards panels", () => {
    const body = {
      type: "workspace_create_directory",
      cwd: "/repo",
      threadId: "goat2-remote:node-b:thr-9",
      relativePath: "new",
    } as const;
    expect(scopeRemoteThreadCommand(body)).toBeInstanceOf(Goat2CommandError);
    expect(scopeRemoteThreadCommand(body, { remotePanels: () => true })).toMatchObject({
      threadId: "thr-9",
      relativePath: "new",
      machine: { nodeId: "node-b" },
    });
  });

  it("makes a folder in the browsed folder on the paired host and answers its name and full path", async () => {
    const host = makeHostDouble({
      command: (frame) =>
        frame.type === "create_directory"
          ? {
              type: "command_result",
              ok: true,
              value: { directoryCreated: { name: "new-app", fullPath: "/home/me/Developer/new-app" } },
            }
          : undefined,
    });
    const made = await withWire(host, (wire) =>
      createGoat2Directory(wire, { parentPath: "~/Developer/", name: "new-app" }),
    );
    expect(made).toEqual({ name: "new-app", fullPath: "/home/me/Developer/new-app" });
    const sent = host.sent.filter((frame) => frame.type === "create_directory");
    expect(sent).toHaveLength(1);
    // A phone never names another machine: the host refuses create_directory with machine on a phone socket.
    expect(Object.keys(sent[0] ?? {}).sort()).toEqual(["clientRequestId", "name", "parentPath", "reqId", "type"]);
  });

  it("passes a create_directory refusal through and fails on a missing answer", async () => {
    const refused = makeHostDouble({ command: () => refusal("already_exists", "taken") });
    expect(
      await withWire(refused, (wire) => Effect.flip(createGoat2Directory(wire, { parentPath: "/tmp/", name: "x" }))),
    ).toMatchObject({ reason: "already_exists", message: "taken" });
    const empty = makeHostDouble({ command: () => ({ type: "command_result", ok: true }) });
    const error = await withWire(empty, (wire) =>
      Effect.flip(createGoat2Directory(wire, { parentPath: "/tmp/", name: "x" })),
    );
    expect(String((error as Error).message)).toMatch(/directoryCreated/);
  });

  it("is reachable as session methods", async () => {
    expect(typeof goat2Methods[GOAT2_WORKSPACE_CREATE_DIRECTORY_METHOD]).toBe("function");
    expect(typeof goat2Methods[GOAT2_CREATE_DIRECTORY_METHOD]).toBe("function");
    const host = makeHostDouble({
      command: (frame) =>
        frame.type === "create_directory"
          ? { type: "command_result", ok: true, value: { directoryCreated: { name: "n", fullPath: "/p/n" } } }
          : undefined,
    });
    const handler = goat2Methods[GOAT2_CREATE_DIRECTORY_METHOD];
    const made = await withWire(host, (wire) =>
      handler?.(wire, { parentPath: "/p/", name: "n" }) as Effect.Effect<unknown, unknown>,
    );
    expect(made).toEqual({ name: "n", fullPath: "/p/n" });
  });
});
