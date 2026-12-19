import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { classifyHelperGrantRead, detectLinuxDisplayServer } from "./helperReadiness.ts";

describe("Desktop CUA Linux unavailability & display detection (Workstream 3c)", () => {
  it("recognizes TTY Wayland compositor sockets instead of misclassifying as headless", () => {
    assert.equal(detectLinuxDisplayServer({ XDG_SESSION_TYPE: "tty", SWAYSOCK: "/run/user/1000/sway-ipc.sock" }), "wayland");
    assert.equal(detectLinuxDisplayServer({ XDG_SESSION_TYPE: "tty", HYPRLAND_INSTANCE_SIGNATURE: "sig1" }), "wayland");
    assert.equal(detectLinuxDisplayServer({ XDG_SESSION_TYPE: "tty", NIRI_SOCKET: "/run/user/1000/niri.sock" }), "wayland");
    assert.equal(detectLinuxDisplayServer({ XDG_SESSION_TYPE: "tty" }), "headless");
  });

  it("preserves Linux unavailability reasons end-to-end instead of returning false ready or generic copy", () => {
    for (const [statusCode, diagnosticReason] of [
      ["no_display", "Neither WAYLAND_DISPLAY nor DISPLAY is set"],
      ["dbus_session_unavailable", "DBUS_SESSION_BUS_ADDRESS socket missing"],
      ["xdg_runtime_dir_invalid", "XDG_RUNTIME_DIR mode is 0755 instead of 0700"],
      ["wayland_session_unsupported", "GNOME 50 Wayland compositor unsupported"],
      ["wayland_backend_disabled", "Wayland backend disabled by policy"],
      ["display_unavailable", "X11 listener socket /tmp/.X11-unix/X0 unreachable"],
    ] as const) {
      const classified = classifyHelperGrantRead({
        platform: "linux",
        displayServer: "wayland",
        statusCode,
        diagnosticReason,
        accessibility: false,
        screenRecording: false,
      });
      assert.equal(classified.kind, "display_unavailable", statusCode);
      assert.equal(classified.summary, diagnosticReason, statusCode);
    }
  });
});
