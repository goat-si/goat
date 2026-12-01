import * as NodeServices from "@effect/platform-node/NodeServices";
import { assert, describe, it } from "@effect/vitest";
import * as HostProcess from "@goat/shared/HostProcess";
import { spawnAndCollect } from "@goat/provider-core/server/snapshotProbe";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Path from "effect/Path";
import * as ChildProcess from "effect/process/ChildProcess";

import { MAX_CURSOR_STREAMED_OUTPUT_CHARS, streamedOutputTail } from "./turnProjection.ts";
import { cursorWorkspaceMcpServers } from "./workspaceMcpServers.ts";

describe("cursorWorkspaceMcpServers and streamedOutputTail", () => {
  // Windows does not allow folder names that end in whitespace.
  it.effect.skipIf(HostProcess.Platform.defaultValue() === "win32")(
    "loads mcp.json from a workspace whose name ends in whitespace",
    () =>
      Effect.gen(function* () {
        const fileSystem = yield* FileSystem.FileSystem;
        const path = yield* Path.Path;
        const scratch = yield* fileSystem.realPath(
          yield* fileSystem.makeTempDirectoryScoped({ prefix: "cursor-v2-mcp-space-" }),
        );
        const writeConfig = (folder: string, script: string) =>
          Effect.gen(function* () {
            yield* fileSystem.makeDirectory(path.join(folder, ".cursor"), { recursive: true });
            yield* fileSystem.writeFileString(
              path.join(folder, ".cursor", "mcp.json"),
              JSON.stringify({
                mcpServers: { demo: { command: "node", args: [`\${workspaceFolder}/${script}`] } },
              }),
            );
          });
        yield* writeConfig(path.join(scratch, "workspace"), "sibling.js");
        for (const name of ["workspace ", "workspace\n", "workspace\r"]) {
          const workspace = path.join(scratch, name);
          const cwd = path.join(workspace, "app");
          yield* writeConfig(workspace, "server.js");
          yield* fileSystem.makeDirectory(cwd);
          yield* spawnAndCollect("git", ChildProcess.make("git", ["init", workspace]));
          const servers = yield* cursorWorkspaceMcpServers(cwd, {}, { includeProject: true });
          assert.deepEqual(servers, {
            demo: { command: "node", args: [`${workspace}/server.js`], cwd: workspace },
          });
        }
      }).pipe(
        Effect.scoped,
        Effect.provideService(HostProcess.HomeDirectory, "/nonexistent-cursor-home"),
        Effect.provideService(HostProcess.Environment, {}),
        Effect.provide(NodeServices.layer),
      ),
  );

  it("drops a split surrogate pair when retaining streamed shell output", () => {
    const tail = "a".repeat(MAX_CURSOR_STREAMED_OUTPUT_CHARS - 1);
    assert.equal(streamedOutputTail(`😀${tail}`), tail);
    assert.equal(
      streamedOutputTail(`${"x".repeat(MAX_CURSOR_STREAMED_OUTPUT_CHARS)}😀${tail}`),
      tail,
    );
  });
});
