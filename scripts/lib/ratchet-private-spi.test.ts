import test from "node:test";
import assert from "node:assert/strict";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";
import {
  analyzePrivateSpiSource,
  isPrivateSpiSource,
  maskShellComments,
  maskSwiftComments,
  measurePrivateSpiRatchet,
} from "./ratchet-private-spi.ts";

const repoRoot = NodePath.resolve(NodePath.dirname(fileURLToPath(import.meta.url)), "../..");

test("REJ-06 flags SkyLight, CGS, SLS, SLPS, _AXUIElementGetWindow, and PrivateFrameworks in production Rust", () => {
  const violationRust = [
    '#[link(name = "SkyLight", kind = "framework")]',
    'extern "C" {',
    "    fn CGSMainConnectionID() -> u32;",
    "    fn SLSMainConnectionID() -> u32;",
    "    fn SLSAddSurface(cid: u32) -> i32;",
    "    fn _SLPSSetFrontProcessWithOptions(psn: *const u8) -> i32;",
    "    fn _AXUIElementGetWindow(el: *const u8, wid: *mut u32) -> i32;",
    "}",
    'const PATH: &str = "/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight";',
    'const DL: &str = "/System/Library/PrivateFrameworks/HIServices.framework/HIServices";',
  ].join("\n");
  const findings = analyzePrivateSpiSource("crates/goat2-host-cua/src/bad.rs", violationRust);
  assert.deepEqual(
    findings.map((f) => [f.line, f.detail]),
    [
      [1, "REJ-06/SkyLight: SkyLight"],
      [3, "REJ-06/CGS: CGSMainConnectionID"],
      [4, "REJ-06/SLS: SLSMainConnectionID"],
      [5, "REJ-06/SLS: SLSAddSurface"],
      [6, "REJ-06/SLPS: _SLPSSetFrontProcessWithOptions"],
      [7, "REJ-06/AXPrivate: _AXUIElementGetWindow"],
      [9, "REJ-06/PrivateFramework: PrivateFrameworks/SkyLight.framework"],
      [9, "REJ-06/SkyLight: SkyLight"],
      [9, "REJ-06/SkyLight: SkyLight"],
      [10, "REJ-06/PrivateFramework: PrivateFrameworks/HIServices.framework"],
    ],
  );
});

test("REJ-06 ignores public CoreGraphics APIs, Seatbelt generic PrivateFrameworks subpath, comments, and #[cfg(test)]", () => {
  const cleanRust = [
    "// SkyLight CGSMainConnectionID _AXUIElementGetWindow in a comment",
    "/* nested /* SLSMainConnectionID */ _SLPSGetFrontProcess */",
    'extern "C" {',
    "    fn CGSessionCopyCurrentDictionary() -> *const core::ffi::c_void;",
    "}",
    "struct CGSize { width: f64, height: f64 }",
    'const K1: &[u8] = b"kCGSSessionSecureInputPID";',
    'const K2: &[u8] = b"kCGSSessionOnConsoleKey";',
    'const K3: &[u8] = b"CGSSessionScreenIsLocked";',
    'const ATTEST: &str = "SLSA";',
    'const SANDBOX: &str = "(subpath \\"/System/Library/PrivateFrameworks\\")";',
    "#[cfg(test)]",
    "mod tests {",
    '    const FIXTURE: &str = "SkyLight CGSMainConnectionID _AXUIElementGetWindow";',
    "}",
  ].join("\n");
  assert.deepEqual(analyzePrivateSpiSource("crates/goat2-host-cua/src/clean.rs", cleanRust), []);
  assert.deepEqual(analyzePrivateSpiSource("crates/goat2-host-cua/src/foo_tests.rs", 'const X: &str = "SkyLight";'), []);
  assert.deepEqual(analyzePrivateSpiSource("crates/goat2-host-cua/tests/it.rs", 'const X: &str = "SkyLight";'), []);
});

test("REJ-06 scans Swift including multi-line strings while masking comments, plus ObjC/C and helper build scripts", () => {
  const swift = [
    "// SkyLight comment",
    "/* /* CGSMainConnectionID */ */",
    'let publicKey = "CGSSessionScreenIsLocked"',
    'let secureKey = "kCGSSessionSecureInputPID"',
    'let note = """',
    "  // looks like comment inside multiline string",
    "  SkyLight",
    '"""',
    'let sym = dlsym(nil, "_AXUIElementGetWindow")',
  ].join("\n");
  const swiftFindings = analyzePrivateSpiSource("apps/desktop/native/computer-use-helper/Bad.swift", swift);
  assert.deepEqual(
    swiftFindings.map((f) => [f.line, f.detail]),
    [
      [7, "REJ-06/SkyLight: SkyLight"],
      [9, "REJ-06/AXPrivate: _AXUIElementGetWindow"],
    ],
  );
  assert.equal(maskSwiftComments('let x = """\n// keep\n""" // drop').includes("// keep"), true);
  assert.equal(maskSwiftComments('let x = """\n// keep\n""" // drop').includes("drop"), false);

  const objc = [
    "// SkyLight comment",
    'void *h = dlopen("/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight", 0);',
    "extern int CGSMainConnectionID(void);",
  ].join("\n");
  assert.equal(analyzePrivateSpiSource("crates/goat2-host-kit/src/native_macos.m", objc).length, 4);

  const buildSh = [
    "# SLSA build attestation comment with SkyLight",
    'xcrun swiftc -framework SkyLight -o "$OUT" "$SRC"',
  ].join("\n");
  assert.deepEqual(
    analyzePrivateSpiSource("scripts/build-computer-use-helper.sh", buildSh).map((f) => [f.line, f.detail]),
    [[2, "REJ-06/SkyLight: SkyLight"]],
  );
  assert.equal(maskShellComments('echo "# not comment" # real comment').includes("# not comment"), true);
  assert.equal(maskShellComments('echo "# not comment" # real comment').includes("real comment"), false);

  assert.equal(isPrivateSpiSource("apps/desktop/native/computer-use-helper/tests/BadTests.swift"), false);
  assert.equal(isPrivateSpiSource("scripts/test-computer-use-helper.sh"), false);
});

test("live repository has zero REJ-06 private SPI symbols", () => {
  const findings = measurePrivateSpiRatchet(repoRoot);
  assert.deepEqual(findings, [], findings.map((f) => `${f.file}:${f.line} ${f.detail}`).join("\n"));
});
