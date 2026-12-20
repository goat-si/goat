// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { trimEndChars } from "@goat2/client/linear-text";
import { mediaFileReference } from "@goat2/client/runtime/mediaReference";

import { assetMediaActionsSource } from "./ChatMarkdownMedia.tsx";

const ORIGINAL_TRAILING_SEPARATORS = /[\\/]+$/;

function seededTextCases(seed: number, alphabet: ReadonlyArray<string>): ReadonlyArray<string> {
  let state = seed >>> 0;
  const next = () => {
    state = (Math.imul(state, 1_664_525) + 1_013_904_223) >>> 0;
    return state;
  };
  return Array.from({ length: 400 }, () => {
    const length = next() % 65;
    let text = "";
    for (let index = 0; index < length; index += 1) {
      text += alphabet[next() % alphabet.length] ?? "";
    }
    return text;
  });
}

function workspaceActionsSource(workspaceRoot: string, path: string) {
  return assetMediaActionsSource({
    environmentId: EnvironmentId.make("goat2-local"),
    resource: { _tag: "workspace-file", threadId: ThreadId.make("thr_media"), path },
    kind: "image",
    name: path,
    src: null,
    workspaceRoot,
  });
}

describe("linear media workspace-root trimming", () => {
  it("matches the original regex on fixed and seeded paths", () => {
    const fixed = [
      "",
      "/",
      "////",
      "C:\\repo\\",
      "C:/repo/\\",
      "\\\\server\\share\\",
      "/문서/🌐///",
    ];
    const random = seededTextCases(0x9abc2345, ["a", "/", "\\", ".", "é", "🌐"]);
    for (const root of [...fixed, ...random]) {
      expect(trimEndChars(root, "/\\"), JSON.stringify(root)).toBe(
        root.replace(ORIGINAL_TRAILING_SEPARATORS, ""),
      );
    }
  });

  it("preserves media action references for POSIX, Windows, and UNC roots", () => {
    for (const root of ["/repo///", "C:\\repo\\\\", "\\\\server\\share\\\\"]) {
      const expectedPath = `${root.replace(ORIGINAL_TRAILING_SEPARATORS, "")}/image.png`;
      expect(workspaceActionsSource(root, "image.png").reference).toEqual(
        mediaFileReference(expectedPath, root),
      );
    }
  });

  it("bounds trailing-separator work on 65,000-character hostile inputs", () => {
    for (const hostile of ["/".repeat(65_000), "/".repeat(65_000) + "\u0001"]) {
      const meter = { steps: 0 };
      trimEndChars(hostile, "/\\", meter);
      expect(meter.steps).toBeLessThanOrEqual(hostile.length + 1);
    }
  });
});
