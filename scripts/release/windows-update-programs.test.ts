import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { assertUpdateHelperKnowsPrograms } from "./windows-update-programs.ts";

const EXE = "GOAT 2 (Nightly).exe";
/** The programs in the published 0.1.1-nightly.20261228.2 setup, the same for x64 and arm64. */
const SHIPPED = [
  EXE,
  ...[
    "aside-acp.exe", "cua-cursor-theme.exe", "cua-driver-uia.exe", "cua-driver.exe", "goat2-acp-mcp-bridge.exe", "goat2-host.exe",
    "goat2-pen-rust.exe", "goat2-pen.exe", "goat2-screen-cell.exe", "goat2.exe", "hc.exe", "conpty\\x64\\OpenConsole.exe",
  ].map((name) => "resources\\bin\\" + name),
];

describe("assertUpdateHelperKnowsPrograms", () => {
  it("accepts every program of a published setup", () => {
    assertUpdateHelperKnowsPrograms(SHIPPED, EXE);
  });

  it("names a program nobody decided about", () => {
    assert.throws(
      () => assertUpdateHelperKnowsPrograms([...SHIPPED, "resources\\bin\\new-helper.exe"], EXE),
      /does not know resources\\bin\\new-helper\.exe\. Add a program GOAT starts/u,
    );
  });
});
