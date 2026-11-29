import { describe, expect, it } from "vitest";
// Lane F, review P1 on cae5ff1: the branch picker's ref list is read again after the host reconnects and when the
// picker opens (refreshLocalStatusForPicker), so a read made while disconnected never sticks.
import type { HostClient } from "../../../host/client.ts";
import { bumpGoat2Refs, goat2RefsRevision, setGoat2RefsClient, subscribeGoat2Refs, vcsEnvironment } from "./vcs";

function fakeClient() {
  let connection = "closed";
  const listeners = new Set<() => void>();
  const client = {
    getSnapshot: () => ({ connection }),
    subscribe: (cb: () => void) => { listeners.add(cb); return () => { listeners.delete(cb); }; },
  } as unknown as HostClient;
  return { client, set: (c: string) => { connection = c; for (const l of listeners) l(); }, listeners };
}

describe("refs revision (BranchToolbar seam)", () => {
  it("rises when the host connects again, once per reconnect, and on a picker refresh", async () => {
    const { client, set, listeners } = fakeClient();
    setGoat2RefsClient(client);
    setGoat2RefsClient(client); // installed on every render: one watcher
    expect(listeners.size).toBe(1);
    let heard = 0;
    const stop = subscribeGoat2Refs(() => { heard++; });
    const r0 = goat2RefsRevision();
    set("connecting");
    expect(goat2RefsRevision()).toBe(r0);
    set("open");
    set("open");
    expect(goat2RefsRevision()).toBe(r0 + 1);
    set("closed");
    set("open");
    expect(goat2RefsRevision()).toBe(r0 + 2);
    await vcsEnvironment.refreshLocalStatusForPicker.run(undefined as never, { environmentId: "e" as never, input: {} });
    expect(goat2RefsRevision()).toBe(r0 + 3);
    bumpGoat2Refs();
    expect(heard).toBe(4);
    stop();
    setGoat2RefsClient(null);
    expect(listeners.size).toBe(0);
  });
});
