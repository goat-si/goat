import { describe, expect, it } from "@effect/vitest";
import { Schema } from "effect";
import {
  DeviceServiceState,
  EasDeviceHostConfig,
  EasDeviceHostConfigs,
  SshDeviceHostConfigs,
} from "./device.ts";
import { secretSettingsFields } from "./settings.ts";

const decodeSshHosts = Schema.decodeUnknownSync(SshDeviceHostConfigs);
const decodeEas = Schema.decodeUnknownSync(EasDeviceHostConfigs);
const encodeState = Schema.encodeSync(DeviceServiceState);
const decodeState = Schema.decodeUnknownSync(DeviceServiceState);
const decodeOlderState = Schema.decodeUnknownSync(
  Schema.Struct({
    hosts: Schema.Array(
      Schema.Struct({ id: Schema.String, kind: Schema.Literals(["local", "ssh"]) }),
    ),
  }),
);

describe("device host security, bounds, and wire compatibility", () => {
  it("marks EAS accessToken as a secret, bounds session durations, and keeps legacy SSH/EAS wire compat", () => {
    expect(secretSettingsFields(EasDeviceHostConfig)).toEqual(["accessToken"]);
    expect(decodeSshHosts([{ id: "mac", label: "Mac mini", target: "alex@mac" }])).toEqual([
      { kind: "ssh", id: "mac", label: "Mac mini", target: "alex@mac" },
    ]);
    expect(() =>
      decodeEas([{ kind: "eas", id: "eas", label: "EAS", maxSessionMinutes: 600 }]),
    ).toThrow();
    expect(() =>
      decodeEas([{ kind: "eas", id: "eas", label: "EAS", maxSessionMinutes: 10 }]),
    ).toThrow();

    const summary = {
      label: "Host",
      platforms: [],
      hubInstalled: true,
      agentDeviceInstalled: true,
    };
    const state = {
      hosts: [
        { ...summary, id: "local", kind: "local" as const },
        { ...summary, id: "eas", kind: "eas" as const },
      ],
      hostStatus: "ready" as const,
      hostStatuses: {},
      devices: [],
      sessions: [],
      onboardingCompleted: true,
      agentAccessEnabled: true,
      hubBasePath: "/api/device-hub",
      revision: 1,
    };
    const wire = encodeState(state);
    expect(decodeOlderState(wire).hosts.map((host) => host.id)).toEqual(["local"]);
    expect(decodeState(wire).hosts).toEqual(state.hosts);
  });
});
