import { describe, expect, it } from "vite-plus/test";

import {
  liveAccessPreviewGate,
  remoteLiveAccessFromHost,
  type MobileRemoteLiveAccess,
} from "./remoteLiveAccess.logic";

const supported = (devices: string, desktop: string, browser: string) =>
  remoteLiveAccessFromHost({ state: "supported", access: { devices, desktop, browser } });

describe("remote live access on the phone", () => {
  it("reads the host's answer and refuses anything that is not three known modes", () => {
    expect(remoteLiveAccessFromHost({ state: "outdated" })).toEqual({ status: "outdated" });
    expect(supported("off", "view", "control")).toEqual({
      status: "supported",
      access: { devices: "off", desktop: "view", browser: "control" },
    });
    expect(supported("off", "ask", "control")).toEqual({ status: "unavailable" });
    expect(remoteLiveAccessFromHost({ state: "supported" })).toEqual({ status: "unavailable" });
    expect(remoteLiveAccessFromHost(null)).toEqual({ status: "unavailable" });
  });

  it("off blocks the surface's preview and view keeps it open without control", () => {
    const access = supported("off", "view", "control");
    expect(liveAccessPreviewGate(access, "devices", false)).toEqual({ blockReason: "live_access_off", viewOnly: false });
    expect(liveAccessPreviewGate(access, "desktop", false)).toEqual({ blockReason: null, viewOnly: true });
    expect(liveAccessPreviewGate(access, "browser", false)).toEqual({ blockReason: null, viewOnly: false });
  });

  it("never limits another machine's thread, an older host or an answer still loading", () => {
    const closed = supported("off", "off", "off");
    expect(liveAccessPreviewGate(closed, "desktop", true)).toEqual({ blockReason: null, viewOnly: false });
    const open: ReadonlyArray<MobileRemoteLiveAccess> = [
      { status: "loading" },
      { status: "unsupported" },
      { status: "unavailable" },
      { status: "outdated" },
    ];
    for (const access of open) {
      expect(liveAccessPreviewGate(access, "browser", false)).toEqual({ blockReason: null, viewOnly: false });
    }
  });
});
