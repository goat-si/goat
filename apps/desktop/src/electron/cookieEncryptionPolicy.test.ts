import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  COOKIE_ENCRYPTION_FUSE_REQUIRED,
  detectInsecureCookieSwitches,
  enforcePackagedCookieEncryptionPolicy,
  ERR_COOKIE_ENCRYPTION_DOWNGRADE,
  type CookieCommandLineLike,
} from "./cookieEncryptionPolicy.ts";

function fakeCommandLine(switches: Record<string, string | boolean>): CookieCommandLineLike {
  return {
    hasSwitch(name: string): boolean {
      return Object.prototype.hasOwnProperty.call(switches, name);
    },
    getSwitchValue(name: string): string {
      const value = switches[name];
      return typeof value === "string" ? value : "";
    },
  };
}

describe("cookieEncryptionPolicy", () => {
  it("requires EnableCookieEncryption fuse alignment", () => {
    assert.equal(COOKIE_ENCRYPTION_FUSE_REQUIRED, true);
  });

  it("allows benign desktop argv and OS-backed password store switches", () => {
    assert.deepEqual(
      detectInsecureCookieSwitches(
        ["GOAT 2.exe", "--safe-mode", "--password-store=gnome-libsecret", "--", "--password-store=basic"],
        fakeCommandLine({ "password-store": "gnome-libsecret" }),
      ),
      [],
    );
  });

  it("detects plaintext --password-store=basic in equals, split-token, quoted, and mixed-case forms", () => {
    assert.deepEqual(detectInsecureCookieSwitches(["app", "--password-store=basic"]), ["--password-store=basic"]);
    assert.deepEqual(detectInsecureCookieSwitches(["app", "--PASSWORD-STORE", "BASIC"]), ["--password-store=basic"]);
    assert.deepEqual(detectInsecureCookieSwitches(["app", '--password-store="basic"']), ["--password-store=basic"]);
  });

  it("detects mock-store downgrade switches in argv and Electron commandLine", () => {
    assert.deepEqual(detectInsecureCookieSwitches(["app", "--use-mock-keychain"]), ["--use-mock-keychain"]);
    assert.deepEqual(detectInsecureCookieSwitches(["app", "--Use-Mock-Keychain=1"]), ["--use-mock-keychain"]);
    assert.deepEqual(
      detectInsecureCookieSwitches(["app"], fakeCommandLine({ "password-store": "basic", "use-mock-keychain": true })),
      ["--password-store=basic", "--use-mock-keychain"],
    );
  });

  it("fails closed and exits packaged builds on downgrade switches", () => {
    const logs: string[] = [];
    const exitCodes: number[] = [];
    const result = enforcePackagedCookieEncryptionPolicy({
      argv: ["GOAT 2.exe", "--password-store", "basic"],
      isPackaged: true,
      log: (line) => logs.push(line),
      exit: (code) => exitCodes.push(code),
    });

    assert.equal(result.ok, false);
    assert.equal(result.enforced, true);
    assert.deepEqual(result.violations, ["--password-store=basic"]);
    assert.deepEqual(exitCodes, [1]);
    assert.equal(logs.length, 1);
    assert.match(logs[0] ?? "", new RegExp(ERR_COOKIE_ENCRYPTION_DOWNGRADE, "u"));
  });

  it("logs without exiting in unpackaged development runs", () => {
    const logs: string[] = [];
    const exitCodes: number[] = [];
    const result = enforcePackagedCookieEncryptionPolicy({
      argv: ["electron", ".", "--use-mock-keychain"],
      isPackaged: false,
      log: (line) => logs.push(line),
      exit: (code) => exitCodes.push(code),
    });

    assert.equal(result.ok, true);
    assert.equal(result.enforced, false);
    assert.deepEqual(result.violations, ["--use-mock-keychain"]);
    assert.deepEqual(exitCodes, []);
    assert.equal(logs.length, 1);
  });
});
