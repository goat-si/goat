import { describe, expect, it } from "vitest";
import { remoteBotModelLock, type RemoteBotModelInput } from "./remoteBotModel.ts";

const HUB = { nodeId: "m-hub", name: "Hub Mac" };
const unsupported = (m: { nodeId: string; name: string }) => "locked on " + m.name;
const input = (patch: Partial<RemoteBotModelInput>): RemoteBotModelInput =>
  ({ machine: HUB, tab: false, remoteBots: true, remoteThreadCommands: true, catalogError: null, ...patch });

describe("remoteBotModelLock", () => {
  it("never locks a bot of this host", () => {
    expect(remoteBotModelLock(input({ machine: null, remoteBots: false, catalogError: "x" }), unsupported)).toBeNull();
    expect(remoteBotModelLock(input({ machine: undefined, remoteBots: null }), unsupported)).toBeNull();
  });

  it("unlocks a remote bot's default model when this host forwards update_bot and the machine answers", () => {
    expect(remoteBotModelLock(input({}), unsupported)).toBeNull();
  });

  it("keeps an honest lock when this host cannot forward update_bot (older host or no status yet)", () => {
    expect(remoteBotModelLock(input({ remoteBots: false }), unsupported)).toBe("locked on Hub Mac");
    expect(remoteBotModelLock(input({ remoteBots: null }), unsupported)).toBe("locked on Hub Mac");
  });

  it("locks with the machine's own refusal while its models cannot be read (offline, older peer)", () => {
    expect(remoteBotModelLock(input({ catalogError: "Hub Mac is offline or unreachable" }), unsupported)).toBe("Hub Mac is offline or unreachable");
  });

  it("gates a chat tab on remoteThreadCommands (change_thread), not remoteBots", () => {
    expect(remoteBotModelLock(input({ tab: true, remoteBots: false, remoteThreadCommands: true }), unsupported)).toBeNull();
    expect(remoteBotModelLock(input({ tab: true, remoteBots: true, remoteThreadCommands: false }), unsupported)).toBe("locked on Hub Mac");
  });
});
