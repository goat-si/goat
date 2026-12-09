import { describe, expect, it } from "vitest";
import type { HostSettings } from "@goat2/contracts-rs";
import { DEFAULT_HOST_SETTINGS } from "@goat2/client";
import { knowsLiveAccess, liveAccessPatch, liveAccessSupport, resolveRemoteLiveAccess } from "./remoteLiveAccess.ts";

const current: HostSettings = { ...DEFAULT_HOST_SETTINGS };
const { remoteLiveAccess: _gone, ...older } = DEFAULT_HOST_SETTINGS;
const old = older as HostSettings;

describe("remote live access support", () => {
  it("reads the remoteLiveAccess key on the raw settings frame", () => {
    expect(knowsLiveAccess(null)).toBeNull();
    expect(knowsLiveAccess(current)).toBe(true);
    expect(knowsLiveAccess(old)).toBe(false);
  });

  it("needs the target, and for another machine this app's host too", () => {
    expect(liveAccessSupport({ target: null, home: true, isRemote: false })).toBe("loading");
    expect(liveAccessSupport({ target: current, home: null, isRemote: false })).toBe("ready");
    expect(liveAccessSupport({ target: old, home: true, isRemote: false })).toBe("target_outdated");
    expect(liveAccessSupport({ target: old, home: false, isRemote: true })).toBe("target_outdated");
    expect(liveAccessSupport({ target: current, home: null, isRemote: true })).toBe("loading");
    expect(liveAccessSupport({ target: current, home: false, isRemote: true })).toBe("home_outdated");
    expect(liveAccessSupport({ target: current, home: true, isRemote: true })).toBe("ready");
    expect(liveAccessSupport({ target: current, home: true, isRemote: false, isAllEnvironments: true })).toBe("all_environments");
  });

  it("reads an absent surface as control, as the host does, and patches one surface", () => {
    expect(resolveRemoteLiveAccess(undefined)).toEqual({ devices: "control", desktop: "control", browser: "control" });
    expect(resolveRemoteLiveAccess({ desktop: "off" })).toEqual({ devices: "control", desktop: "off", browser: "control" });
    expect(liveAccessPatch("devices", "view")).toEqual({ remoteLiveAccess: { devices: "view" } });
  });
});
