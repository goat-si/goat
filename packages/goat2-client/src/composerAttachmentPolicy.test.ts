import { describe, expect, it } from "vitest";
import {
  classifyLocalDropPath,
  composerAttachmentDedupKeys,
  cyrb53,
  deduplicateAttachmentBatch,
  isMacOsEphemeralDragTempPath,
  isOnlyMacOsEphemeralTempPaths,
  isSensitiveLocalFilePath,
  isUncOrNetworkPath,
} from "./composerAttachmentPolicy.ts";

describe("attachment deduplication", () => {
  it("keeps a file whose content hash differs even when its metadata matches", () => {
    const item = { type: "file" as const, name: "a.txt", mimeType: "text/plain", sizeBytes: 4, lastModified: 1000 };
    const existing = [{ ...item, contentHash: "first" }];
    const incoming = [{ ...item, contentHash: "second" }, { ...item, contentHash: undefined }, { ...item, contentHash: "first" }];
    const result = deduplicateAttachmentBatch(existing, incoming, composerAttachmentDedupKeys);
    expect(result.accepted).toEqual(incoming.slice(0, 2));
    expect(result.duplicates).toEqual([incoming[2]]);
  });

  it("deduplicates attachments across existing and incoming batches by content hash, URI, or metadata", () => {
    const existing = [
      { id: "1", type: "file" as const, name: "a.txt", mimeType: "text/plain", sizeBytes: 120, lastModified: 1000 },
      { id: "2", type: "file" as const, name: "pasted-text.txt", mimeType: "text/plain", sizeBytes: 5120, contentHash: cyrb53("same log") },
    ];
    const incoming = [
      { id: "3", type: "file" as const, name: "a.txt", mimeType: "text/plain", sizeBytes: 120, lastModified: 1000 },
      { id: "4", type: "file" as const, name: "pasted-text-2.txt", mimeType: "text/plain", sizeBytes: 5120, contentHash: cyrb53("same log") },
      { id: "5", type: "file" as const, name: "b.txt", mimeType: "text/plain", sizeBytes: 240, lastModified: 2000 },
      { id: "6", type: "file" as const, name: "b.txt", mimeType: "text/plain", sizeBytes: 240, lastModified: 2000 },
    ];
    const result = deduplicateAttachmentBatch(existing, incoming, (item) =>
      composerAttachmentDedupKeys(item),
    );
    expect(result.accepted.map((item) => item.id)).toEqual(["5"]);
    expect(result.duplicates.map((item) => item.id)).toEqual(["3", "4", "6"]);
  });
});

describe("classifyLocalDropPath (zero-copy workspace vs drag-temp / UNC / remote)", () => {
  it("blocks ephemeral folders", () => {
    expect(classifyLocalDropPath({filePath: "/var/folders/ab/cd/T/TemporaryItems/NSIRD_x/folder", workspaceCwd: null, isRemoteThread: false, isDirectory: true})).toEqual({kind: "blocked_ephemeral_folder", reason: "ephemeral_drag_temp"});
  });

  it("recognizes only absolute ephemeral paths and local file URLs", () => {
    const path = "/var/folders/ab/cd/T/TemporaryItems/NSIRD_x/my file.png";
    expect(isOnlyMacOsEphemeralTempPaths(` ${path} \nfile:///var/folders/ab/cd/T/TemporaryItems/NSIRD_x/my%20file.png`)).toBe(true);
    for (const text of ["", " ", "/work/file.png", "/var/folders/ab/cd/T/TemporaryItems/other/file", `${path}\nhello`, "TemporaryItems/NSIRD_x/file", "file://remote/var/folders/ab/cd/T/TemporaryItems/NSIRD_x/file", "file:///var/folders/ab/cd/T/TemporaryItems/NSIRD_x/%ZZ"]) {
      expect(isOnlyMacOsEphemeralTempPaths(text)).toBe(false);
    }
  });

  it("requires ephemeral paths to name the pasted files when names are given", () => {
    const path = "/var/folders/ab/cd/T/TemporaryItems/NSIRD_x/my file.png";
    expect(isOnlyMacOsEphemeralTempPaths(path, ["my file.png"])).toBe(true);
    expect(isOnlyMacOsEphemeralTempPaths(`${path}\n/var/folders/ab/cd/T/TemporaryItems/NSIRD_y/notes.txt`, ["my file.png"])).toBe(false);
    expect(isOnlyMacOsEphemeralTempPaths(path, ["other.png"])).toBe(false);
    expect(isOnlyMacOsEphemeralTempPaths(path, [])).toBe(false);
  });

  const drop = (filePath: string, options: Partial<Parameters<typeof classifyLocalDropPath>[0]> = {}) =>
    classifyLocalDropPath({ filePath, workspaceCwd: "/Users/dev/repo", isRemoteThread: false, ...options });

  it("keeps workspace paths relative and rejects prefix collisions and traversal", () => {
    expect(drop("/Users/dev/repo/src/index.ts")).toEqual({
      kind: "workspace_reference", relativePath: "src/index.ts", reason: "workspace_file",
    });
    for (const path of ["/Users/dev/repo-2/src/index.ts", "/Users/dev/repo/../secret.env"]) {
      expect(drop(path)).toMatchObject({ kind: "copy_upload", reason: "outside_workspace" });
    }
  });

  it("distinguishes temporary, network, media and remote drops", () => {
    const nsird = "/var/folders/ab/cd1234/T/TemporaryItems/NSIRD_Preview_xyz/doc.txt";
    expect(isMacOsEphemeralDragTempPath(nsird)).toBe(true);
    expect(drop(nsird, { workspaceCwd: "/var/folders/ab/cd1234/T" })).toEqual({
      kind: "copy_upload", reason: "ephemeral_drag_temp",
    });
    const unc = "\\\\fileserver\\share\\notes.txt";
    expect(isUncOrNetworkPath(unc)).toBe(true);
    expect(isUncOrNetworkPath("//fileserver/share/notes.txt")).toBe(true);
    expect(drop(unc, { workspaceCwd: "\\\\fileserver\\share" })).toEqual({ kind: "copy_upload", reason: "network_path" });
    expect(drop("/Users/dev/repo/screenshot.png", { isMedia: true })).toEqual({ kind: "copy_upload", reason: "media_attachment" });
    expect(drop("/Users/dev/repo/src/index.ts", { isRemoteThread: true })).toEqual({ kind: "remote_draft_upload", reason: "remote_thread" });
    expect(drop("/Users/dev/repo/src", { isRemoteThread: true, isDirectory: true })).toEqual({
      kind: "blocked_remote_folder", reason: "remote_folder_unsupported",
    });
  });

  it("blocks mixed-slash UNC paths, sensitive credential/OS paths, and symlinks while allowing safe large local direct-path passthrough", () => {
    const fiftyMb = 50 * 1024 * 1024;
    const sixtyMb = 60 * 1024 * 1024;

    expect(isUncOrNetworkPath("\\/fileserver/share/huge.bin")).toBe(true);
    expect(isUncOrNetworkPath("/\\fileserver\\share\\huge.bin")).toBe(true);

    // Sensitive path denylist (including NTFS ADS `:stream`, trailing dots, coding & OS vaults).
    for (const secret of [
      "/Users/dev/.ssh/id_rsa",
      "/Users/dev/repo/.env",
      "/Users/dev/repo/.env.",
      "/Users/dev/repo/.env:ads",
      "/Users/dev/.codex/auth.json",
      "/Users/dev/.claude/.credentials.json",
      "/Users/dev/.gemini/oauth_creds.json",
      "/etc/shadow",
      "/dev/fd/3",
      "/proc/self/environ",
      "/Users/dev/.goat2/threads/t1/goat.jsonl",
      "/Users/dev/service.macaroon",
      "/Users/dev/vault.psafe3",
      "/Users/dev/vault.enpassdb",
      "/Users/dev/service-firebase-adminsdk-prod.json",
      "/Users/dev/account-recovery-codes.txt",
    ]) {
      expect(isSensitiveLocalFilePath(secret), secret).toBe(true);
    }
    expect(isSensitiveLocalFilePath("/Users/dev/repo/.env.example")).toBe(false);
    expect(isSensitiveLocalFilePath("/Users/dev/.goat2/worktrees/proj/big.csv")).toBe(false);

    const large = { fileSizeBytes: sixtyMb, maxUploadBytes: fiftyMb };
    const outside = "/Users/dev/Downloads/dataset.parquet";
    const inside = "/Users/dev/repo/data/huge.csv";
    expect(drop(outside, large)).toEqual({
      kind: "direct_path_passthrough", filePath: outside, relativePath: outside,
      insideWorkspace: false, reason: "exceeds_upload_limit",
    });
    expect(drop(inside, large)).toEqual({
      kind: "direct_path_passthrough", filePath: inside, relativePath: "data/huge.csv",
      insideWorkspace: true, reason: "exceeds_upload_limit",
    });
    expect(drop(outside, { ...large, isRemoteThread: true })).toEqual({ kind: "remote_draft_upload", reason: "remote_thread" });
    expect(drop("/Users/dev/Downloads/symlink.bin", { ...large, isSymlink: true })).toEqual({
      kind: "copy_upload", reason: "symlink_path",
    });
    expect(drop("/Users/dev/repo/.env", large)).toEqual({ kind: "copy_upload", reason: "sensitive_path" });
    expect(drop("\\/fileserver/share/huge.bin", large)).toEqual({ kind: "copy_upload", reason: "network_path" });
  });
});
