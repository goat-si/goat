import { EnvironmentId } from "@goat2/contracts";
import { describe, expect, it } from "vite-plus/test";

import { mobileOneHopDemand } from "../../connection/one-hop-demand-instance";
import { focusedRouteEnvironmentId, reportConnectionRoute } from "./connection-surface";

const home = { name: "Home" };

describe("connection surface from navigation", () => {
  it("names the machine of the focused pushed screen and nothing on a list", () => {
    expect(focusedRouteEnvironmentId(undefined)).toBeNull();
    expect(focusedRouteEnvironmentId({ index: 0, routes: [home] })).toBeNull();
    // A thread the user went back from is not focused any more.
    expect(
      focusedRouteEnvironmentId({
        index: 0,
        routes: [home, { name: "Thread", params: { environmentId: "env-a", threadId: "t" } }],
      }),
    ).toBeNull();
    expect(
      focusedRouteEnvironmentId({
        index: 1,
        routes: [home, { name: "Thread", params: { environmentId: "env-a", threadId: "t" } }],
      }),
    ).toBe(EnvironmentId.make("env-a"));
    expect(
      focusedRouteEnvironmentId({
        index: 1,
        routes: [home, { name: "Notes", params: { environmentId: ["env-b"], path: "x" } }],
      }),
    ).toBe(EnvironmentId.make("env-b"));
    // Nested navigators: the deepest focused route with a machine wins.
    expect(
      focusedRouteEnvironmentId({
        index: 1,
        routes: [
          home,
          {
            name: "Settings",
            state: {
              index: 1,
              routes: [
                { name: "SettingsHome" },
                { name: "SettingsEnvironment", params: { environmentId: "env-c" } },
              ],
            },
          },
        ],
      }),
    ).toBe(EnvironmentId.make("env-c"));
    expect(
      focusedRouteEnvironmentId({
        index: 1,
        routes: [home, { name: "GoatBot", params: { botId: "goat" } }],
      }),
    ).toBeNull();
  });

  it("reports the route to the app's 1-hop controller", () => {
    reportConnectionRoute({
      index: 1,
      routes: [home, { name: "Thread", params: { environmentId: "env-d", threadId: "t" } }],
    });
    expect(mobileOneHopDemand.snapshot().surface.routeEnvironmentId).toBe(
      EnvironmentId.make("env-d"),
    );
    reportConnectionRoute({ index: 0, routes: [home] });
    expect(mobileOneHopDemand.snapshot().surface.routeEnvironmentId).toBeNull();
  });
});
