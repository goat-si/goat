import { expect, it } from "vite-plus/test";

import {
  mobileBotComputerReachable,
  mobileBotComputerRows,
  mobileBotComputerStateText,
} from "./mobileBotComputerRows";
import { remoteMachineKey } from "../fleet/threadMachine";
import { EnvironmentId } from "@goat2/contracts";

const hub = EnvironmentId.make("hub");
const english = (source: string, options?: Readonly<Record<string, unknown>>) =>
  source.replace(/\{(\w+)\}/g, (_, key: string) => String(options?.[key] ?? ""));
const words = (rows: ReturnType<typeof mobileBotComputerRows>) =>
  rows.map((row) => `${row.label}: ${mobileBotComputerStateText(row, english)}${row.home ? " (home)" : ""}`);

it("reads a saved computer by this phone's own connection, never as online", () => {
  const rows = mobileBotComputerRows({
    saved: [
      { environmentId: "hub", label: "Studio", phase: "connected" },
      { environmentId: "laptop", label: "Laptop", phase: "available" },
      { environmentId: "mini", label: "Mini", phase: "reconnecting" },
      { environmentId: "nas", label: "NAS", phase: "offline" },
      { environmentId: "old", label: "Old", phase: "unsupported" },
    ],
    fleet: [],
    homeId: "hub",
  });
  expect(words(rows)).toEqual([
    "Studio: Connected (home)",
    "Mini: Checking…",
    "Laptop: Saved · not connected",
    "NAS: Offline",
    "Old: Can't connect",
  ]);
  expect(rows.filter(mobileBotComputerReachable).map((row) => row.label)).toEqual(["Studio"]);
});

it("reads a fleet member online only while the computer reporting it is connected", () => {
  const fleet = [
    {
      environmentId: remoteMachineKey(hub, "node-a"),
      label: "Render box",
      status: "online" as const,
    },
    { environmentId: remoteMachineKey(hub, "node-b"), label: "Pi", status: "offline" as const },
  ];
  const live = mobileBotComputerRows({
    saved: [{ environmentId: "hub", label: "Studio", phase: "connected" }],
    fleet,
    homeId: "hub",
  });
  expect(words(live)).toEqual([
    "Studio: Connected (home)",
    "Render box: Online via Studio",
    "Pi: Offline",
  ]);
  // The fleet list is the hub's last word: once the hub's connection drops it proves nothing.
  const stale = mobileBotComputerRows({
    saved: [{ environmentId: "hub", label: "Studio", phase: "reconnecting" }],
    fleet,
    homeId: "hub",
  });
  expect(words(stale)).toEqual([
    "Studio: Checking… (home)",
    "Pi: Checking…",
    "Render box: Checking…",
  ]);
  expect(stale.some(mobileBotComputerReachable)).toBe(false);
});

it("keeps computers that share a name apart, each with its own state and home mark", async () => {
  const rows = mobileBotComputerRows({
    saved: [
      { environmentId: "hub", label: "Studio", phase: "connected" },
      { environmentId: "home-mac", label: "Mac", phase: "offline" },
      { environmentId: "laptop", label: "Laptop", phase: "available" },
    ],
    fleet: [
      // Another computer called Mac, online in the hub's fleet: it never makes the home reachable.
      { environmentId: remoteMachineKey(hub, "node-m"), label: "Mac", status: "online" },
      { environmentId: remoteMachineKey(hub, "node-l"), label: "laptop", status: "online" },
      // A direct entry, not a fleet member: the saved list already reads it.
      { environmentId: hub, label: "Studio", status: "online" },
    ],
    homeId: "home-mac",
  });
  expect(words(rows)).toEqual([
    "Mac: Offline (home)",
    "Studio: Connected",
    "laptop: Online via Studio",
    "Mac: Online via Studio",
    "Laptop: Saved · not connected",
  ]);
  expect(rows.filter((row) => row.home).map((row) => row.state)).toEqual(["offline"]);
});

it("says a fleet member switched Off here is switched off and cannot be worked on (#4778)", () => {
  const rows = mobileBotComputerRows({
    saved: [{ environmentId: "hub", label: "Studio", phase: "connected" }],
    fleet: [
      { environmentId: remoteMachineKey(hub, "node-l"), label: "Laptop", status: "switched_off" },
      { environmentId: remoteMachineKey(hub, "node-p"), label: "Pi", status: "offline" },
    ],
    homeId: "hub",
  });
  expect(words(rows)).toEqual(["Studio: Connected (home)", "Pi: Offline", "Laptop: Switched off"]);
  expect(rows.filter(mobileBotComputerReachable).map((row) => row.label)).toEqual(["Studio"]);
});

it("words every computer state through the translator", () => {
  const marked = (source: string, options?: Readonly<Record<string, unknown>>) => "KO:" + english(source, options);
  const states = ["connected", "online", "checking", "saved", "offline", "switched_off", "error"] as const;
  expect(states.map((state) => mobileBotComputerStateText({ state, via: null }, marked))).toEqual([
    "KO:Connected",
    "KO:Online",
    "KO:Checking…",
    "KO:Saved · not connected",
    "KO:Offline",
    "KO:Switched off",
    "KO:Can't connect",
  ]);
  expect(mobileBotComputerStateText({ state: "online", via: "Studio" }, marked)).toBe("KO:Online via Studio");
});
