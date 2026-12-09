import { describe, expect, it, vi } from "vite-plus/test";

import { createPenPaths, penFailureOf } from "./penPaths";

describe("penFailureOf", () => {
  it("reads the bridge's sentinels and close codes", () => {
    const coded = (code: string, message: string) => Object.assign(new Error(message), { code });
    expect(penFailureOf(coded("ERR_PEN_REFUSED", "ERR_PEN_REFUSED: ERR_PEN_UNLISTED: the node refused"))).toBe("not-listed");
    expect(penFailureOf(coded("ERR_PEN_REFUSED", "ERR_PEN_REFUSED: ERR_PEN_UNREGISTERED: not running"))).toBe("unregistered");
    expect(penFailureOf(coded("ERR_PEN_REFUSED", "ERR_PEN_REFUSED: the node refused this phone (4401)"))).toBe("not-admitted");
    expect(penFailureOf(coded("ERR_PEN_OVER_CAP", "ERR_PEN_OVER_CAP: cap"))).toBe("over-cap");
    expect(penFailureOf(coded("ERR_PEN_OPEN", "mobile: the node is offline (4404)"))).toBe("node-offline");
    expect(penFailureOf(coded("ERR_PEN_OPEN", "the node is busy (4429): try again"))).toBe("busy");
    expect(penFailureOf(coded("ERR_PEN_OPEN", "context deadline exceeded"))).toBe("unreachable");
    expect(penFailureOf(coded("ERR_PEN_OPEN", "mobile: no direct path answered"))).toBe("unreachable");
    expect(penFailureOf(coded("ERR_PEN_OPEN", "dial tcp 100.64.0.1:47021: connect: connection refused"))).toBe("unreachable");
    // Every other native failure is wrapped as ERR_PEN_OPEN too: a bad key or config is no network answer.
    expect(penFailureOf(coded("ERR_PEN_OPEN", "mobile: bad noise key: illegal base64"))).toBe("other");
    expect(penFailureOf(coded("ERR_PEN_OPEN", "invalid native Pen result"))).toBe("other");
    expect(penFailureOf(new Error("boom"))).toBe("other");
    expect(penFailureOf(undefined, 4404)).toBe("node-offline");
    expect(penFailureOf(undefined, 4401)).toBe("not-admitted");
    expect(penFailureOf(undefined, 1000)).toBeNull();
  });
});

describe("createPenPaths", () => {
  it("tracks each machine's live sockets, the latest path and how the last one ended", () => {
    let now = 1;
    const paths = createPenPaths(() => now);
    const seen = vi.fn();
    const stop = paths.subscribe(seen);
    expect(paths.get("node-a")).toEqual({ connected: false, path: null, failure: null, at: 0 });
    paths.opened("node-a", "s1", "relay");
    expect(paths.get("node-a")).toEqual({ connected: true, path: "relay", failure: null, at: 1 });
    now = 2;
    paths.opened("node-a", "s2", "direct");
    expect(paths.get("node-a").path).toBe("direct");
    paths.closed("node-a", "s2", null);
    expect(paths.get("node-a")).toEqual({ connected: true, path: "relay", failure: null, at: 2 });
    now = 3;
    paths.closed("node-a", "s1", "unreachable");
    expect(paths.get("node-a")).toEqual({ connected: false, path: null, failure: "unreachable", at: 3 });
    paths.failed("node-b", "not-listed");
    expect(paths.get("node-b").failure).toBe("not-listed");
    expect(seen).toHaveBeenCalledTimes(5);
    stop();
    paths.forget("node-a");
    expect(seen).toHaveBeenCalledTimes(5);
    expect(paths.get("node-a").at).toBe(0);
  });

  it("keeps the same object while nothing changed (a stable external store)", () => {
    const paths = createPenPaths(() => 1);
    paths.opened("node-a", "s1", "relay");
    expect(paths.get("node-a")).toBe(paths.get("node-a"));
  });
});
