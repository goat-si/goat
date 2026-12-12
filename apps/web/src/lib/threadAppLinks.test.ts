import { describe, expect, it } from "vitest";
import { parseThreadStartPath, threadAppLinkUrl, threadLinkBase } from "./threadAppLinks.ts";

describe("thread app links (#5665)", () => {
  it("links from the desktop channel scheme or the page's origin, and nowhere else", () => {
    expect(threadLinkBase({ protocol: "goat2-nightly:", origin: "null" })).toEqual({ kind: "scheme", scheme: "goat2-nightly" });
    expect(threadLinkBase({ protocol: "goat2:", origin: "null" })).toEqual({ kind: "scheme", scheme: "goat2" });
    expect(threadLinkBase({ protocol: "https:", origin: "https://app.trygoat.ai" })).toEqual({ kind: "origin", origin: "https://app.trygoat.ai" });
    expect(threadLinkBase({ protocol: "file:", origin: "null" })).toBeNull();
    expect(threadLinkBase({ protocol: "goat:", origin: "null" })).toBeNull();
    expect(threadLinkBase(undefined)).toBeNull();
  });

  it("writes the thread id and machine as encoded parts", () => {
    expect(threadAppLinkUrl({ kind: "scheme", scheme: "goat2-nightly" }, "thr_1")).toBe("goat2-nightly://threads/thr_1");
    expect(threadAppLinkUrl({ kind: "scheme", scheme: "goat2" }, "a/b c", "node:b")).toBe("goat2://threads/a%2Fb%20c?machine=node%3Ab");
    expect(threadAppLinkUrl({ kind: "origin", origin: "http://127.0.0.1:5733" }, "thr_1")).toBe("http://127.0.0.1:5733/threads/thr_1");
  });

  it("reads a start path back and keeps the page's other parameters", () => {
    expect(parseThreadStartPath({ pathname: "/threads/a%2Fb%20c", search: "?machine=node%3Ab&fake=1", hash: "#x" })).toEqual({
      threadId: "a/b c",
      machineId: "node:b",
      rest: "/?fake=1#x",
    });
    expect(parseThreadStartPath({ pathname: "/threads/thr_1/", search: "", hash: "" })).toEqual({ threadId: "thr_1", machineId: null, rest: "/" });
    for (const pathname of ["/", "/threads/", "/threads/a/b", "/popout/thread/thr_1", "/threads/%ZZ"]) {
      expect(parseThreadStartPath({ pathname, search: "", hash: "" }), pathname).toBeNull();
    }
    expect(parseThreadStartPath({ pathname: "/threads/thr_1", search: "?machine=a&machine=b", hash: "" })).toBeNull();
  });
});
