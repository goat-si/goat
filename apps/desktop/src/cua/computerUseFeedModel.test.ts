import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  activateDesktopApp,
  activateDesktopAppDetailed,
  sanitizeDesktopAppName,
  type DesktopAppCommandResult,
  type DesktopAppCommandRunner,
} from "./computerUseFeedModel.ts";

interface RecordedCall {
  readonly command: string;
  readonly args: readonly string[];
  readonly env?: Readonly<Record<string, string | undefined>>;
}

function makeFakeRunner(
  handler: (call: RecordedCall) => DesktopAppCommandResult | Promise<DesktopAppCommandResult>,
): { runner: DesktopAppCommandRunner; calls: RecordedCall[] } {
  const calls: RecordedCall[] = [];
  const runner: DesktopAppCommandRunner = async (command, args, options) => {
    const call: RecordedCall = {
      command,
      args: [...args],
      ...(options?.env !== undefined ? { env: options.env } : {}),
    };
    calls.push(call);
    return handler(call);
  };
  return { runner, calls };
}

describe("WL-308 cross-OS activateDesktopApp", () => {
  it("sanitizes app names and rejects option injection or control characters before running any command", async () => {
    const { runner, calls } = makeFakeRunner(() => ({ ok: true }));

    for (const bad of ["", "   ", "-a", "--evil", "Notepad\nwhoami", "App\x00Name", "a".repeat(129)]) {
      assert.equal(sanitizeDesktopAppName(bad), undefined, bad);
      const res = await activateDesktopAppDetailed(bad, { platform: "win32", runCommand: runner });
      assert.equal(res.ok, false);
      if (!res.ok) assert.equal(res.reason, "invalid_app_name");
    }
    assert.equal(calls.length, 0);
  });

  it("activates apps on macOS using open -a without shell interpolation", async () => {
    const { runner, calls } = makeFakeRunner(() => ({ ok: true }));
    const res = await activateDesktopAppDetailed("Visual Studio Code", {
      platform: "darwin",
      runCommand: runner,
    });
    assert.deepEqual(res, { ok: true, platform: "darwin", method: "macos-open" });
    assert.deepEqual(calls, [{ command: "open", args: ["-a", "Visual Studio Code"] }]);
  });

  it("activates apps on Windows via static PowerShell Win32 SetForegroundWindow with env-passed target (zero script injection)", async () => {
    const maliciousLookingName = "App $(calc.exe); 'quoted' `tick`";
    const { runner, calls } = makeFakeRunner(() => ({ ok: true, stdout: "ACTIVATED\n" }));
    const res = await activateDesktopAppDetailed(maliciousLookingName, {
      platform: "win32",
      runCommand: runner,
      env: { PATH: "C:\\Windows\\System32" },
    });
    assert.deepEqual(res, { ok: true, platform: "win32", method: "windows-win32" });
    assert.equal(calls.length, 1);
    const call = calls[0]!;
    assert.equal(call.command, "powershell.exe");
    assert.ok(call.args.includes("-NoProfile"));
    assert.ok(call.args.includes("-NonInteractive"));
    const script = call.args[call.args.indexOf("-Command") + 1] ?? "";
    assert.match(script, /SetForegroundWindow/);
    // Critical security invariant: the app name MUST NEVER be interpolated into the PowerShell script string.
    assert.equal(script.includes(maliciousLookingName), false);
    assert.equal(script.includes("calc.exe"), false);
    assert.equal(call.env?.GOAT2_ACTIVATE_APP_NAME, maliciousLookingName);
  });

  it("returns structured window_not_found and tool_unavailable results on Windows", async () => {
    const notFound = makeFakeRunner(() => ({ ok: false, code: 2, stderr: "WINDOW_NOT_FOUND" }));
    const resNotFound = await activateDesktopAppDetailed("Notepad", {
      platform: "win32",
      runCommand: notFound.runner,
    });
    assert.equal(resNotFound.ok, false);
    if (!resNotFound.ok) {
      assert.equal(resNotFound.reason, "window_not_found");
    }

    const missingTools = makeFakeRunner(() => ({ ok: false, code: "ENOENT", error: "spawn ENOENT" }));
    const resMissing = await activateDesktopAppDetailed("Notepad", {
      platform: "win32",
      runCommand: missingTools.runner,
    });
    assert.equal(resMissing.ok, false);
    if (!resMissing.ok) {
      assert.equal(resMissing.reason, "tool_unavailable");
    }
    assert.deepEqual(
      missingTools.calls.map((c) => c.command),
      ["powershell.exe", "pwsh"],
    );
  });

  it("activates apps on Linux via wmctrl, falls back to xdotool, and returns structured failure when both are unavailable", async () => {
    // 1. wmctrl succeeds directly
    const wmctrlOk = makeFakeRunner((call) => {
      if (call.command === "wmctrl" && call.args[0] === "-a") return { ok: true };
      return { ok: false, code: 1 };
    });
    const r1 = await activateDesktopAppDetailed("Firefox", { platform: "linux", runCommand: wmctrlOk.runner });
    assert.deepEqual(r1, { ok: true, platform: "linux", method: "linux-wmctrl" });
    assert.deepEqual(wmctrlOk.calls, [{ command: "wmctrl", args: ["-a", "Firefox"] }]);

    // 2. wmctrl unavailable -> xdotool fallback searches (escaping regex metacharacters) and activates numeric window id
    const xdotoolFallback = makeFakeRunner((call) => {
      if (call.command === "wmctrl") return { ok: false, code: "ENOENT", error: "not found" };
      if (call.command === "xdotool" && call.args[0] === "search") {
        return { ok: true, stdout: "41943051\n41943052\n" };
      }
      if (call.command === "xdotool" && call.args[0] === "windowactivate") {
        return { ok: true };
      }
      return { ok: false, code: 1 };
    });
    const r2 = await activateDesktopAppDetailed("C++ IDE (1)", {
      platform: "linux",
      runCommand: xdotoolFallback.runner,
    });
    assert.deepEqual(r2, { ok: true, platform: "linux", method: "linux-xdotool" });
    assert.deepEqual(xdotoolFallback.calls, [
      { command: "wmctrl", args: ["-a", "C++ IDE (1)"] },
      { command: "xdotool", args: ["search", "--onlyvisible", "--name", "C\\+\\+ IDE \\(1\\)"] },
      { command: "xdotool", args: ["windowactivate", "41943051"] },
    ]);

    // 3. Neither wmctrl nor xdotool available -> explicit structured tool_unavailable failure
    const noneAvail = makeFakeRunner(() => ({ ok: false, code: "ENOENT", error: "spawn ENOENT" }));
    const r3 = await activateDesktopAppDetailed("Firefox", {
      platform: "linux",
      env: { XDG_SESSION_TYPE: "wayland" },
      runCommand: noneAvail.runner,
    });
    assert.equal(r3.ok, false);
    if (!r3.ok) {
      assert.equal(r3.reason, "tool_unavailable");
      assert.match(r3.diagnostic, /Wayland|wmctrl|xdotool/i);
      assert.deepEqual(r3.triedMethods, ["linux-wmctrl", "linux-xdotool"]);
    }

    // 4. Explicit options.env is forwarded to wmctrl and xdotool invocations on Linux
    const forwardedEnv = { DISPLAY: ":42", XAUTHORITY: "/tmp/xauth-test", XDG_SESSION_TYPE: "x11" };
    const envCheck = makeFakeRunner((call) => {
      if (call.command === "wmctrl") return { ok: false, code: 1 };
      if (call.command === "xdotool" && call.args[0] === "search") return { ok: true, stdout: "9001\n" };
      if (call.command === "xdotool" && call.args[0] === "windowactivate") return { ok: true };
      return { ok: false, code: 1 };
    });
    const r4 = await activateDesktopAppDetailed("Firefox", {
      platform: "linux",
      env: forwardedEnv,
      runCommand: envCheck.runner,
    });
    assert.deepEqual(r4, { ok: true, platform: "linux", method: "linux-xdotool" });
    assert.equal(envCheck.calls.length, 4);
    for (const call of envCheck.calls) {
      assert.deepEqual(call.env, forwardedEnv);
    }

    // 5. activateDesktopApp convenience wrapper logs failure and resolves void cleanly
    const logs: string[] = [];
    await activateDesktopApp("Firefox", {
      platform: "linux",
      runCommand: noneAvail.runner,
      log: (m) => logs.push(m),
    });
    assert.equal(logs.length, 1);
    assert.match(logs[0] ?? "", /tool_unavailable/);
  });
});
