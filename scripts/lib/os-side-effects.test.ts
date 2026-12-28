import test from "node:test";
import assert from "node:assert/strict";
import { analyzeOsSideEffects, isOsSideEffectSource } from "./os-side-effects.ts";
import { OS_SIDE_EFFECT_ALLOWLIST } from "./os-side-effect-allowlist.ts";

const rules = (file: string, text: string) => analyzeOsSideEffects(file, text).map((x) => x.line + " " + x.detail.split(":")[0]);

test("prompting and surprising OS APIs count in production TS, Rust, Swift and Go", () => {
  assert.deepEqual(rules("apps/desktop/src/a.ts", 'app.focus({ steal: true });\nshell.openExternal(url);\nawait systemPreferences.askForMediaAccess("microphone");\n'), ["1 OS-FOCUS", "2 OS-LAUNCH", "3 OS-TCC"]);
  assert.deepEqual(rules("crates/a/src/lib.rs", 'let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 5353))?;\nCommand::new("xdg-open");\n'), ["1 OS-LISTEN", "2 OS-LAUNCH"]);
  assert.deepEqual(rules("apps/desktop/native/x/main.swift", "NSApp.activate(ignoringOtherApps: true)\nCGRequestScreenCaptureAccess()\n"), ["1 OS-FOCUS", "2 OS-TCC"]);
  assert.deepEqual(rules("apps/desktop/native/x/x.m", "// UNUserNotificationCenter\n[[UNUserNotificationCenter currentNotificationCenter] requestAuthorizationWithOptions:0];\n"), ["2 OS-NOTIFY"]);
  assert.deepEqual(rules("pen/internal/x/x.go", 'ln, err := net.Listen("tcp", ":47021")\nexec.Command("open", p)\n'), ["1 OS-LISTEN", "2 OS-LAUNCH"]);
});

test("comments, Rust test modules, tests, mobile and Go test harnesses do not count", () => {
  assert.deepEqual(rules("apps/desktop/src/a.ts", "// shell.openExternal(url)\n/* app.focus({ steal: true }) */\nconst s = 'x';\n"), []);
  assert.deepEqual(rules("crates/a/src/lib.rs", "#[cfg(test)]\nmod tests { fn t() { let _ = Ipv4Addr::UNSPECIFIED; } }\n"), []);
  for (const file of ["apps/desktop/src/a.test.ts", "pen/internal/x/x_test.go", "pen/internal/logintest/cmd/main.go", "crates/a/tests/a.rs"]) {
    assert.equal(isOsSideEffectSource(file), false, file);
  }
});

test("clipboard writes in apps/web are left to the browser's user-activation rule", () => {
  assert.deepEqual(rules("apps/web/src/a.ts", "await navigator.clipboard.writeText(x);\nclipboard.writeText(x);\n"), []);
  assert.deepEqual(rules("apps/desktop/src/a.ts", "clipboard.writeText(x);\n"), ["1 OS-CLIPBOARD"]);
});

test("an allowlisted file passes up to its cap and fails on one more site", () => {
  const file = "crates/goat2-sandbox/src/egress_proxy/dial.rs";
  const cap = OS_SIDE_EFFECT_ALLOWLIST[file]?.maxMatches ?? 0;
  assert.equal(cap, 1);
  assert.deepEqual(rules(file, "let a = Ipv4Addr::UNSPECIFIED;\n"), []);
  assert.deepEqual(rules(file, "let a = Ipv4Addr::UNSPECIFIED;\nlet b = Ipv4Addr::UNSPECIFIED;\n"), ["2 OS-LISTEN"]);
});

test("every allowlist entry names a rule and a reason", () => {
  for (const [file, entry] of Object.entries(OS_SIDE_EFFECT_ALLOWLIST)) {
    assert.match(entry.rules, /^OS-[A-Z]+(?:, OS-[A-Z]+)*$/u, file);
    assert.ok(entry.reason.length > 10 && entry.maxMatches > 0, file);
  }
});
test("Swift block comments nest; permission requests count (review r1)", () => {
  assert.deepEqual(rules("apps/desktop/native/x/main.swift", "/* outer /* inner */ CGRequestScreenCaptureAccess() */\nlet a = 1\n"), []);
  assert.deepEqual(rules("apps/desktop/src/a.ts", "/* a /* b */ shell.openExternal(u);\n"), ["1 OS-LAUNCH"]);
  assert.deepEqual(rules("apps/web/src/a.ts", "await Notification.requestPermission();\n"), ["1 OS-NOTIFY"]);
});

test("Go raw strings keep backslashes literal, so a comment after one stays masked (review r2)", () => {
  const go = 'var s = `a\\`\n// net.Listen("tcp", x)\nnet.Listen("tcp", y)\n';
  assert.deepEqual(rules("pen/internal/x/x.go", go), ["3 OS-LISTEN"]);
});
