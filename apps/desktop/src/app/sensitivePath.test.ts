import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { isSensitiveCredentialPath } from "./sensitivePath.ts";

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
    ]) assert.equal(isSensitiveCredentialPath(path), true, path);
  });

  it("blocks invisible and bidi controls before a path can be trusted", () => {
    for (const codePoint of ["\u202A", "\u202E", "\u2066", "\u200B", "\u200F", "\uFEFF"]) {
      assert.equal(isSensitiveCredentialPath(`/workspace/${codePoint}name`), true);
    }
  });

  it("reads Windows separators, letter case and trailing dots or spaces, and lets ordinary data folders through", () => {
    for (const path of ["C:\\Users\\a\\.ENPASSDB\\data", "/home/a/1Password-Credentials. /data", "/home/a/.sops.yaml../data"]) {
      assert.equal(isSensitiveCredentialPath(path), true, path);
    }
    for (const path of ["/home/a/.goat2", "C:\\Users\\a\\.goat2-dev", "/home/a/my-1password-credentials-notes", "/home/\uD64D\uAE38\uB3D9/.goat2"]) {
      assert.equal(isSensitiveCredentialPath(path), false, path);
    }
  });
});
