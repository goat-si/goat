import { describe, expect, it } from "vitest";
import { isSensitiveCredentialPath } from "../src/index.ts";

describe("sensitive path guard", () => {
  it("blocks credential and build-chain file names in any path segment", () => {
    for (const path of [
      "/workspace/.enpassdb",
      "/workspace/backup.keychain-db",
      "/workspace/service.macaroon",
      "/workspace/password.psafe3",
      "/workspace/1password-credentials",
      "/workspace/app-firebase-adminsdk-prod.json",
      "/workspace/user-recovery-codes.txt",
      "/workspace/.sops.yaml",
    ]) expect(isSensitiveCredentialPath(path), path).toBe(true);
  });

  it("blocks invisible and bidi controls before a path can be trusted", () => {
    for (const codePoint of ["\u202A", "\u202E", "\u2066", "\u200B", "\u200F", "\uFEFF"]) {
      expect(isSensitiveCredentialPath(`/workspace/${codePoint}name`)).toBe(true);
    }
  });
});
