import { describe, expect, it } from "vite-plus/test";
import { deviceToolUpdatePolicy, deviceToolVersionLabels } from "./device.ts";

describe("deviceToolVersionLabels and deviceToolUpdatePolicy", () => {
  it("omits the retired empty agent slot and reports only expo-device-hub", () => {
    const tools = {
      hub: {
        requiredVersion: "0.19.1",
        installedVersions: ["0.19.1"],
        runningVersion: "0.19.1",
      },
      agent: {
        requiredVersion: "",
        installedVersions: [],
        runningVersion: null,
      },
    };
    expect(deviceToolVersionLabels(tools)).toEqual([
      "Device hub: installed 0.19.1; required 0.19.1; running 0.19.1.",
    ]);
    expect(deviceToolUpdatePolicy(tools)).toContain("Required tools are installed automatically");
  });

  it("does not falsely report update pending when agent requiredVersion is empty", () => {
    const tools = {
      hub: {
        requiredVersion: "0.19.1",
        installedVersions: ["0.19.1"],
        runningVersion: "0.19.1",
      },
      agent: {
        requiredVersion: "",
        installedVersions: ["0.20.0"],
        runningVersion: null,
      },
    };
    expect(deviceToolUpdatePolicy(tools)).toContain("Required tools are installed automatically");
  });

  it("still displays agent versions reported by mixed-version peers", () => {
    const tools = {
      hub: {
        requiredVersion: "0.19.1",
        installedVersions: ["0.19.1"],
        runningVersion: "0.19.1",
      },
      agent: {
        requiredVersion: "0.21.0",
        installedVersions: ["0.21.0"],
        runningVersion: null,
      },
    };
    expect(deviceToolVersionLabels(tools)).toEqual([
      "Device hub: installed 0.19.1; required 0.19.1; running 0.19.1.",
      "Agent tools: installed 0.21.0; required 0.21.0.",
    ]);
  });
});
