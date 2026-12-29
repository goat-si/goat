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

const launch = (overrides: Partial<RemoteLaunchInput> = {}): RemoteLaunchInput => ({
  host: "builder",
  threadId: "remote-thread",
  title: "Stored title",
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
      launches: [launch(), launch({ host: "laptop", threadId: null })],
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

  it("prefers the dispatched copy and refuses ambiguity or the dispatcher itself", () => {
    const resolve = (...shells: RemoteLaunchShell[]) =>
      presentRemoteLaunches({ dispatcherEnvironmentId: dispatcher, launches: [launch()], shells })[0]?.launches[0]?.ref;
    const copied = shell(copy, "remote-thread");
    expect(resolve(copied, shell(builder, "remote-thread", dispatcher))).toEqual(scopeThreadRef(builder, "remote-thread"));
    expect(resolve(copied, shell(builder, "remote-thread"))).toBeNull();
    expect(resolve(shell(dispatcher, "remote-thread"))).toBeNull();
  });
});
