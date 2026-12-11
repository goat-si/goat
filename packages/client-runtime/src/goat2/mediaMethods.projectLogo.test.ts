import { AssetWorkspaceAssetNotFoundError } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import { describe, expect, it } from "vite-plus/test";
import { createGoat2AssetUrl } from "./mediaMethods.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

type CommandAnswer = NonNullable<ReturnType<NonNullable<NonNullable<Parameters<typeof makeHostDouble>[0]>["command"]>>>;

/** A host whose workspace "/repo" holds the given folders (path -> children), answering list and asset frames. */
const hostWith = (tree: Record<string, ReadonlyArray<{ readonly path: string; readonly kind: "file" | "directory" }>>) =>
  makeHostDouble({
    command: (frame): CommandAnswer | undefined => {
      if (frame.type === "workspace_list_entries") {
        const entries = tree[frame.directoryPath];
        return entries
          ? { type: "command_result", ok: true, value: { workspaceListing: { entries: [...entries], truncated: false } } }
          : { type: "command_result", ok: false, error: { code: "not_found", reason: "directory_list_failed", message: "missing", retryable: false } };
      }
      if (frame.type === "workspace_asset_url") {
        return { type: "command_result", ok: true, value: { assetUrl: { relativeUrl: `/api/assets/tok/${frame.relativePath}`, expiresAt: 1_900_000_000_000 } } };
      }
      return undefined;
    },
  });

const mint = (tree: Parameters<typeof hostWith>[0], path?: string) =>
  Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const host = hostWith(tree);
        const wire = yield* makeGoat2Wire(host.socket);
        yield* wire.hello;
        const result = yield* createGoat2AssetUrl(wire, {
          resource: { _tag: "project-favicon", cwd: "/repo", ...(path ? { path } : {}) },
        }).pipe(Effect.result);
        return { result, sent: host.sent.filter((frame) => frame.type.startsWith("workspace_")) };
      }),
    ),
  );

describe("GOAT 2 project logo asset (project-favicon over workspace_list_entries + workspace_asset_url)", () => {
  it("finds public/favicon.svg and mints it inside the workspace", async () => {
    const { result, sent } = await mint({ "": [{ path: "public", kind: "directory" }], public: [{ path: "public/favicon.svg", kind: "file" }] });
    expect(result._tag).toBe("Success");
    if (result._tag === "Success") {
      expect(result.success.relativeUrl).toBe("/api/assets/tok/public/favicon.svg");
      expect(result.success.sourcePath).toBe("public/favicon.svg");
    }
    expect(sent).toEqual([
      expect.objectContaining({ type: "workspace_list_entries", cwd: "/repo", directoryPath: "" }),
      expect.objectContaining({ type: "workspace_list_entries", cwd: "/repo", directoryPath: "public" }),
      expect.objectContaining({ type: "workspace_asset_url", cwd: "/repo", relativePath: "public/favicon.svg" }),
    ]);
  });

  it("answers not found without minting when the repository has no logo", async () => {
    const { result, sent } = await mint({ "": [{ path: "README.md", kind: "file" }] });
    expect(result._tag).toBe("Failure");
    if (result._tag === "Failure") expect(result.failure).toBeInstanceOf(AssetWorkspaceAssetNotFoundError);
    expect(sent.map((frame) => frame.type)).toEqual(["workspace_list_entries"]);
  });

  it("mints a project's own faviconPath without listing, and refuses one outside the workspace", async () => {
    const own = await mint({}, "brand/mark.png");
    expect(own.result._tag).toBe("Success");
    expect(own.sent).toEqual([expect.objectContaining({ type: "workspace_asset_url", relativePath: "brand/mark.png" })]);
    const escaping = await mint({ "": [{ path: "favicon.ico", kind: "file" }] }, "../../etc/passwd.png");
    // An unsafe faviconPath is ignored, never minted: the repository's own logo is found instead.
    expect(escaping.sent.some((frame) => "relativePath" in frame && String(frame.relativePath).includes(".."))).toBe(false);
    expect(escaping.sent.at(-1)).toEqual(expect.objectContaining({ type: "workspace_asset_url", relativePath: "favicon.ico" }));
  });
});
