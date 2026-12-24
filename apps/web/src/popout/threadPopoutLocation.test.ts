import { describe, expect, it } from "vitest";
import {
  buildArtifactPopoutPath,
  buildSurfacePopoutPath,
  isValidSurfaceTargetPath,
  parsePopoutLocation,
  parseThreadPopoutLocation,
} from "./threadPopoutLocation.ts";

describe("threadPopoutLocation (thread + standalone surface popouts)", () => {
  it("parses plain thread popout routes identically to before", () => {
    expect(parsePopoutLocation("/popout/thread/t%3A1", "")).toEqual({
      kind: "thread",
      threadId: "t:1",
      machineId: null,
    });
    expect(parsePopoutLocation("/popout/thread/t-1", "?machine=node-b")).toEqual({
      kind: "thread",
      threadId: "t-1",
      machineId: "node-b",
    });
    expect(parseThreadPopoutLocation("/popout/thread/t-1", "?machine=node-b")).toEqual({
      threadId: "t-1",
      machineId: "node-b",
    });
  });

  it("parses and builds standalone file, diff, and terminal popout URLs", () => {
    const filePath = buildSurfacePopoutPath({
      threadId: "thr_1",
      machineId: "node-b",
      surface: "file",
      environmentId: "local",
      targetPath: "docs/spec v2.docx",
    });
    const fileUrl = new URL(filePath, "http://127.0.0.1:5733");
    expect(parsePopoutLocation(fileUrl.pathname, fileUrl.search)).toEqual({
      kind: "surface",
      threadId: "thr_1",
      machineId: "node-b",
      surface: "file",
      environmentId: "local",
      targetPath: "docs/spec v2.docx",
    });

    const diffPath = buildSurfacePopoutPath({
      threadId: "thr_2",
      machineId: null,
      surface: "diff",
      environmentId: "local",
      diffScope: "branch",
      baseRef: "origin/goat2",
      targetPath: "apps/web/src/App.tsx",
    });
    const diffUrl = new URL(diffPath, "http://127.0.0.1:5733");
    expect(parsePopoutLocation(diffUrl.pathname, diffUrl.search)).toEqual({
      kind: "surface",
      threadId: "thr_2",
      machineId: null,
      surface: "diff",
      environmentId: "local",
      diffScope: "branch",
      baseRef: "origin/goat2",
      targetPath: "apps/web/src/App.tsx",
    });

    const termPath = buildSurfacePopoutPath({
      threadId: "thr_3",
      machineId: null,
      surface: "terminal",
      environmentId: "local",
      terminalId: "term_01",
      cwd: "/workspace/repo",
    });
    const termUrl = new URL(termPath, "http://127.0.0.1:5733");
    expect(parsePopoutLocation(termUrl.pathname, termUrl.search)).toEqual({
      kind: "surface",
      threadId: "thr_3",
      machineId: null,
      surface: "terminal",
      environmentId: "local",
      terminalId: "term_01",
      cwd: "/workspace/repo",
    });
  });

  it("isolates parseThreadPopoutLocation outbox keys for surface popouts so they never collide with thread popouts or each other", () => {
    const fileA = parseThreadPopoutLocation("/popout/thread/thr_1", "?surface=file&env=local&path=src/a.ts");
    const fileB = parseThreadPopoutLocation("/popout/thread/thr_1", "?surface=file&env=local&path=src/b.ts");
    const thread = parseThreadPopoutLocation("/popout/thread/thr_1", "");
    expect(fileA).not.toBeNull();
    expect(fileB).not.toBeNull();
    expect(fileA?.threadId).not.toBe(thread?.threadId);
    expect(fileA?.threadId).not.toBe(fileB?.threadId);
    expect(fileA?.threadId.startsWith("__surface__:file:thr_1:")).toBe(true);
  });

  it("fails closed on invalid surfaces, missing required targets, path traversal, encoded traversal, control chars, and raw :remote: keys", () => {
    for (const [pathname, search] of [
      ["/popout/thread/thr_1", "?surface=settings"],
      ["/popout/thread/thr_1", "?surface=file"],
      ["/popout/thread/thr_1", "?surface=file&path=..%2Fsecret.env"],
      ["/popout/thread/thr_1", "?surface=file&path=a/..%20/b"],
      ["/popout/thread/thr_1", "?surface=file&path=%2Fetc%2Fpasswd"],
      ["/popout/thread/thr_1", "?surface=file&path=C%3A%5CWindows%5Cwin.ini"],
      ["/popout/thread/thr_1", "?surface=file&path=~/id_rsa"],
      ["/popout/thread/thr_1", "?surface=file&path=src%2Fa.ts%00"],
      ["/popout/thread/thr_1", "?surface=file&path=src/folder/"],
      ["/popout/thread/thr_1", "?surface=terminal"],
      ["/popout/thread/thr_1", "?surface=terminal&terminalId=bad%20id"],
      ["/popout/thread/thr_1", "?surface=terminal&terminalId=t1&cwd=%2Ftmp%2F%07"],
      ["/popout/thread/thr_1", "?surface=diff&scope=invalid"],
      ["/popout/thread/thr_1", "?surface=diff&env=bad%20env"],
      ["/popout/thread/thr_1", "?surface=diff&machine=bad%20node"],
      ["/popout/thread/thr_1", "?surface=file&path=."],
      ["/popout/thread/thr_1", "?surface=file&path=%20src/a.ts"],
      ["/popout/thread/" + encodeURIComponent(':remote:["n1","t1"]'), ""],
    ]) {
      expect(parsePopoutLocation(pathname, search), `${pathname}${search}`).toBeNull();
      expect(parseThreadPopoutLocation(pathname, search), `${pathname}${search}`).toBeNull();
    }

    expect(isValidSurfaceTargetPath("src/index.ts")).toBe(true);
    expect(isValidSurfaceTargetPath("docs/Q4 Report.xlsx")).toBe(true);
    expect(isValidSurfaceTargetPath("")).toBe(false);
    expect(isValidSurfaceTargetPath(".")).toBe(false);
    expect(isValidSurfaceTargetPath(" src/index.ts")).toBe(false);
    expect(isValidSurfaceTargetPath("../x")).toBe(false);
    expect(isValidSurfaceTargetPath("/abs/path")).toBe(false);
  });

  it("reads an artifact's page back and refuses a malformed one", () => {
    const ref = { artifactId: "art_0123456789abcdef0123456789abcdef", machineId: "peer-b", version: 3 };
    const read = (path: string) => { const url = new URL(path, "https://goat.test"); return parsePopoutLocation(url.pathname, url.search); };
    expect(read(buildArtifactPopoutPath(ref))).toEqual({ kind: "artifact", ...ref });
    expect(read(buildArtifactPopoutPath({ ...ref, machineId: null, version: null }))).toEqual({ kind: "artifact", ...ref, machineId: null, version: null });
    for (const path of ["thr_1?surface=artifact", ref.artifactId + "?surface=artifact&version=0", ref.artifactId + "?surface=artifact&machine=a%2Fb"]) {
      expect(read("/popout/thread/" + path)).toBeNull();
    }
  });
});
