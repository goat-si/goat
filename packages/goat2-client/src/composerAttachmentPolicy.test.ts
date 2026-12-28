import { describe, expect, it } from "vitest";
import {
  classifyLocalDropPath,
  composerAttachmentDedupKeys,
  cyrb53,
  cyrb53Bytes,
  deduplicateAttachmentBatch,
  isMacOsEphemeralDragTempPath,
  isOnlyMacOsEphemeralTempPaths,
  isSensitiveLocalFilePath,
  isUncOrNetworkPath,
  summarizeComposerContextBudget,
} from "./composerAttachmentPolicy.ts";

describe("cyrb53 and attachment deduplication", () => {
  it("keeps a file whose content hash differs even when its metadata matches", () => {
    const item = { type: "file" as const, name: "a.txt", mimeType: "text/plain", sizeBytes: 4, lastModified: 1000 };
    const existing = [{ ...item, contentHash: "first" }];
    const incoming = [{ ...item, contentHash: "second" }, { ...item, contentHash: undefined }, { ...item, contentHash: "first" }];
    const result = deduplicateAttachmentBatch(existing, incoming, composerAttachmentDedupKeys);
    expect(result.accepted).toEqual(incoming.slice(0, 2));
    expect(result.duplicates).toEqual([incoming[2]]);
  });
  it("produces deterministic 53-bit hashes for strings and byte arrays", () => {
    expect(cyrb53("hello world")).toBe(cyrb53("hello world"));
    expect(cyrb53("hello world")).not.toBe(cyrb53("hello world!"));
    const bytes = new Uint8Array([104, 101, 108, 108, 111]);
    expect(cyrb53Bytes(bytes)).toBe(cyrb53Bytes(new Uint8Array([104, 101, 108, 108, 111])));
    expect(cyrb53Bytes(bytes)).not.toBe(cyrb53Bytes(new Uint8Array([104, 101, 108, 108, 112])));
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
  it("routes local workspace non-media files to zero-copy workspace references with strict boundary checks", () => {
    expect(
      classifyLocalDropPath({
        filePath: "/Users/dev/repo/src/index.ts",
        workspaceCwd: "/Users/dev/repo",
        isRemoteThread: false,
      }),
    ).toEqual({
      kind: "workspace_reference",
      relativePath: "src/index.ts",
      reason: "workspace_file",
    });

    // Prefix collision guard: /Users/dev/repo-2 must NOT match /Users/dev/repo!
    expect(
      classifyLocalDropPath({
        filePath: "/Users/dev/repo-2/src/index.ts",
        workspaceCwd: "/Users/dev/repo",
        isRemoteThread: false,
      }),
    ).toMatchObject({ kind: "copy_upload", reason: "outside_workspace" });

    // Traversal segment guard
    expect(
      classifyLocalDropPath({
        filePath: "/Users/dev/repo/../secret.env",
        workspaceCwd: "/Users/dev/repo",
        isRemoteThread: false,
      }),
    ).toMatchObject({ kind: "copy_upload", reason: "outside_workspace" });
  });

  it("forces copy_upload on macOS NSIRD_* drag-temp, UNC network paths, media files, and remote threads", () => {
    const nsird = "/var/folders/ab/cd1234/T/TemporaryItems/NSIRD_Preview_xyz/doc.txt";
    expect(isMacOsEphemeralDragTempPath(nsird)).toBe(true);
    expect(
      classifyLocalDropPath({
        filePath: nsird,
        workspaceCwd: "/var/folders/ab/cd1234/T",
        isRemoteThread: false,
      }),
    ).toEqual({ kind: "copy_upload", reason: "ephemeral_drag_temp" });

    expect(isUncOrNetworkPath("\\\\fileserver\\share\\notes.txt")).toBe(true);
    expect(isUncOrNetworkPath("//fileserver/share/notes.txt")).toBe(true);
    expect(
      classifyLocalDropPath({
        filePath: "\\\\fileserver\\share\\notes.txt",
        workspaceCwd: "\\\\fileserver\\share",
        isRemoteThread: false,
      }),
    ).toEqual({ kind: "copy_upload", reason: "network_path" });

    expect(
      classifyLocalDropPath({
        filePath: "/Users/dev/repo/screenshot.png",
        workspaceCwd: "/Users/dev/repo",
        isRemoteThread: false,
        isMedia: true,
      }),
    ).toEqual({ kind: "copy_upload", reason: "media_attachment" });

    expect(
      classifyLocalDropPath({
        filePath: "/Users/dev/repo/src/index.ts",
        workspaceCwd: "/Users/dev/repo",
        isRemoteThread: true,
      }),
    ).toEqual({ kind: "remote_draft_upload", reason: "remote_thread" });

    expect(
      classifyLocalDropPath({
        filePath: "/Users/dev/repo/src",
        workspaceCwd: "/Users/dev/repo",
        isRemoteThread: true,
        isDirectory: true,
      }),
    ).toEqual({ kind: "blocked_remote_folder", reason: "remote_folder_unsupported" });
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

    // Large local file outside workspace -> direct_path_passthrough with absolute path.
    expect(
      classifyLocalDropPath({
        filePath: "/Users/dev/Downloads/dataset.parquet",
        workspaceCwd: "/Users/dev/repo",
        isRemoteThread: false,
        fileSizeBytes: sixtyMb,
        maxUploadBytes: fiftyMb,
      }),
    ).toEqual({
      kind: "direct_path_passthrough",
      filePath: "/Users/dev/Downloads/dataset.parquet",
      relativePath: "/Users/dev/Downloads/dataset.parquet",
      insideWorkspace: false,
      reason: "exceeds_upload_limit",
    });

    // Large local file inside workspace -> direct_path_passthrough with relative path.
    expect(
      classifyLocalDropPath({
        filePath: "/Users/dev/repo/data/huge.csv",
        workspaceCwd: "/Users/dev/repo",
        isRemoteThread: false,
        fileSizeBytes: sixtyMb,
        maxUploadBytes: fiftyMb,
      }),
    ).toEqual({
      kind: "direct_path_passthrough",
      filePath: "/Users/dev/repo/data/huge.csv",
      relativePath: "data/huge.csv",
      insideWorkspace: true,
      reason: "exceeds_upload_limit",
    });

    // Remote thread, symlink, sensitive path, mixed-slash UNC, and NSIRD temp NEVER passthrough.
    expect(
      classifyLocalDropPath({
        filePath: "/Users/dev/Downloads/dataset.parquet",
        workspaceCwd: "/Users/dev/repo",
        isRemoteThread: true,
        fileSizeBytes: sixtyMb,
        maxUploadBytes: fiftyMb,
      }),
    ).toEqual({ kind: "remote_draft_upload", reason: "remote_thread" });

    expect(
      classifyLocalDropPath({
        filePath: "/Users/dev/Downloads/symlink.bin",
        workspaceCwd: "/Users/dev/repo",
        isRemoteThread: false,
        isSymlink: true,
        fileSizeBytes: sixtyMb,
        maxUploadBytes: fiftyMb,
      }),
    ).toEqual({ kind: "copy_upload", reason: "symlink_path" });

    expect(
      classifyLocalDropPath({
        filePath: "/Users/dev/repo/.env",
        workspaceCwd: "/Users/dev/repo",
        isRemoteThread: false,
        fileSizeBytes: sixtyMb,
        maxUploadBytes: fiftyMb,
      }),
    ).toEqual({ kind: "copy_upload", reason: "sensitive_path" });

    expect(
      classifyLocalDropPath({
        filePath: "\\/fileserver/share/huge.bin",
        workspaceCwd: "/Users/dev/repo",
        isRemoteThread: false,
        fileSizeBytes: sixtyMb,
        maxUploadBytes: fiftyMb,
      }),
    ).toEqual({ kind: "copy_upload", reason: "network_path" });
  });
});

describe("summarizeComposerContextBudget", () => {
  it("computes 3-tier context thresholds and draft/paste budget hints", () => {
    expect(
      summarizeComposerContextBudget({ usedTokens: 79_000, maxTokens: 100_000 }),
    ).toMatchObject({ tier: "normal", usedPercentage: 79 });

    expect(
      summarizeComposerContextBudget({ usedTokens: 80_000, maxTokens: 100_000 }),
    ).toMatchObject({ tier: "warning", usedPercentage: 80 });

    expect(
      summarizeComposerContextBudget({ usedTokens: 90_000, maxTokens: 100_000 }),
    ).toMatchObject({ tier: "danger", usedPercentage: 90 });

    expect(
      summarizeComposerContextBudget({
        draftChars: 98_000,
        pastedTextBytes: 12_000,
        attachmentBytes: 4_000,
        attachmentCount: 2,
      }),
    ).toMatchObject({
      draftNearLimit: true,
      draftOverLimit: false,
      estimatedPastedTokens: 3_000,
      totalPayloadBytes: 16_000,
      attachmentCount: 2,
    });
  });
});
