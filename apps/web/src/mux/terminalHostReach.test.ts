import { describe, expect, it } from "vitest";
import { terminalHostReach } from "./terminalHostReach.ts";
import { UNKNOWN_FLEET } from "./fleetGuard.ts";

const fleet = { known: true, online: new Set(["n-on"]), offline: new Set(["n-off"]) };

describe("terminalHostReach", () => {
  it("reads this host's connection first", () => {
    expect(terminalHostReach({ connection: "open", nodeId: null, fleet })).toBe("online");
    expect(terminalHostReach({ connection: "connecting", nodeId: null, fleet })).toBe("reconnecting");
    expect(terminalHostReach({ connection: "closed", nodeId: "n-on", fleet })).toBe("reconnecting");
  });

  it("waits while the fleet has not answered, and calls an unlisted or offline machine offline", () => {
    expect(terminalHostReach({ connection: "open", nodeId: "n-on", fleet: UNKNOWN_FLEET })).toBe("waking");
    expect(terminalHostReach({ connection: "open", nodeId: "n-on", fleet })).toBe("online");
    expect(terminalHostReach({ connection: "open", nodeId: "n-off", fleet })).toBe("offline");
    expect(terminalHostReach({ connection: "open", nodeId: "n-gone", fleet })).toBe("offline");
  });
});
