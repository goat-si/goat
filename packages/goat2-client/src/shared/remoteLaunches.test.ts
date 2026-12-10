import { describe, expect, it } from "vitest";

import {
  presentRemoteLaunches,
  type RemoteLaunchInput,
  type RemoteLaunchShell,
} from "./remoteLaunches.ts";
import { scopeThreadRef } from "./scopedRefs.ts";

const dispatcher = "dispatcher";
const builder = "builder-env";
const copy = "copied-env";

/** A launch record as a host lists it: presentRemoteLaunches passes the whole record through. */
type RemoteLaunch = RemoteLaunchInput & {
  readonly launcherThreadId: string;
  readonly source: "thread" | "task" | "watch";
  readonly state: string | null;
  readonly latest: null;
  readonly hostUnavailableSince: string | null;
  readonly updatedAt: string;
};

const launch = (overrides: Partial<RemoteLaunch> = {}): RemoteLaunch => ({
  host: "builder",
  threadId: "remote-thread",
  title: "Stored title",
  launcherThreadId: "launcher",
  source: "thread",
  state: "running",
  latest: null,
  hostUnavailableSince: null,
  updatedAt: "2026-10-12T10:00:00.000Z",
  ...overrides,
});

const shell = (
  environmentId: string,
  id: string,
  launchedFrom: string | null = null,
): RemoteLaunchShell => ({
  environmentId,
  id,
  title: `Live ${id}`,
  source: launchedFrom === null ? {} : { launchedBy: { environmentId: launchedFrom } },
});

describe("presentRemoteLaunches", () => {
  it("opens a remote thread the client has loaded and learns the host's environment", () => {
    const [group] = presentRemoteLaunches({
      dispatcherEnvironmentId: dispatcher,
      launches: [launch(), launch({ threadId: "archived", title: "Archived" })],
      shells: [shell(builder, "remote-thread", dispatcher)],
    });
    expect(group?.host).toBe("builder");
    expect(group?.environmentId).toBe(builder);
    expect(group?.launches.map((entry) => [entry.ref, entry.title])).toEqual([
      [scopeThreadRef(builder, "remote-thread"), "Live remote-thread"],
      [null, "Archived"],
    ]);
  });

  it("leaves a host unresolved when the client is not connected to it", () => {
    const groups = presentRemoteLaunches({
      dispatcherEnvironmentId: dispatcher,
      launches: [launch(), launch({ host: "laptop", threadId: null, state: "launching" })],
      shells: [],
    });
    expect(groups.map((group) => [group.host, group.environmentId])).toEqual([
      ["builder", null],
      ["laptop", null],
    ]);
    expect(groups.flatMap((group) => group.launches.map((entry) => entry.ref))).toEqual([
      null,
      null,
    ]);
  });

  it("prefers the copy launched from the dispatcher and refuses an ambiguous id", () => {
    const resolved = presentRemoteLaunches({
      dispatcherEnvironmentId: dispatcher,
      launches: [launch()],
      shells: [shell(copy, "remote-thread"), shell(builder, "remote-thread", dispatcher)],
    });
    expect(resolved[0]?.launches[0]?.ref).toEqual(
      scopeThreadRef(builder, "remote-thread"),
    );

    const ambiguous = presentRemoteLaunches({
      dispatcherEnvironmentId: dispatcher,
      launches: [launch()],
      shells: [shell(copy, "remote-thread"), shell(builder, "remote-thread")],
    });
    expect(ambiguous[0]?.launches[0]?.ref).toBeNull();
  });

  it("never resolves a remote thread to the dispatcher itself", () => {
    const [group] = presentRemoteLaunches({
      dispatcherEnvironmentId: dispatcher,
      launches: [launch()],
      shells: [shell(dispatcher, "remote-thread")],
    });
    expect(group?.launches[0]?.ref).toBeNull();
  });
});
