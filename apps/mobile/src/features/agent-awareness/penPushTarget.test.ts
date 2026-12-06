import { describe, expect, it } from "vite-plus/test";

import { configPenPushTarget, parsePenPushTarget } from "./penPushTarget";

describe("parsePenPushTarget", () => {
  it("accepts https and loopback http push base URLs with an account id", () => {
    expect(parsePenPushTarget({ baseUrl: " https://push.example.test/ ", accountId: "acct_1" })).toEqual({
      baseUrl: "https://push.example.test",
      accountId: "acct_1",
    });
    for (const host of ["localhost", "127.0.0.1", "[::1]"]) {
      expect(parsePenPushTarget({ baseUrl: `http://${host}:8080`, accountId: "a" })?.baseUrl).toBe(`http://${host}:8080`);
    }
  });

  it("rejects plain http to a non-loopback host, other schemes and bad URLs", () => {
    expect(parsePenPushTarget({ baseUrl: "http://push.example.test", accountId: "a" })).toBeNull();
    expect(parsePenPushTarget({ baseUrl: "http://127.0.0.2.example.test", accountId: "a" })).toBeNull();
    expect(parsePenPushTarget({ baseUrl: "ftp://push.example.test", accountId: "a" })).toBeNull();
    expect(parsePenPushTarget({ baseUrl: "not a url", accountId: "a" })).toBeNull();
    expect(parsePenPushTarget({ baseUrl: "https://user:pw@push.example.test", accountId: "a" })).toBeNull();
  });

  it("rejects an empty or malformed account id and non-object values", () => {
    expect(parsePenPushTarget({ baseUrl: "https://p.example.test", accountId: "" })).toBeNull();
    expect(parsePenPushTarget({ baseUrl: "https://p.example.test", accountId: "   " })).toBeNull();
    expect(parsePenPushTarget({ baseUrl: "https://p.example.test", accountId: "a/../b" })).toBeNull();
    expect(parsePenPushTarget({ baseUrl: "https://p.example.test" })).toBeNull();
    expect(parsePenPushTarget(null)).toBeNull();
    expect(parsePenPushTarget("https://p.example.test")).toBeNull();
  });
});

describe("configPenPushTarget", () => {
  it("reads extra.goatPenPush and ignores a missing or invalid one", () => {
    expect(configPenPushTarget({ goatPenPush: { baseUrl: "https://p.example.test", accountId: "acct" } })).toEqual({
      baseUrl: "https://p.example.test",
      accountId: "acct",
    });
    expect(configPenPushTarget({})).toBeNull();
    expect(configPenPushTarget(undefined)).toBeNull();
    expect(configPenPushTarget({ goatPenPush: { baseUrl: "http://p.example.test", accountId: "acct" } })).toBeNull();
  });
});
