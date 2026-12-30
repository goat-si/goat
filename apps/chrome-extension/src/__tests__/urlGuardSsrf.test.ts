import { describe, expect, it } from "vitest";
import ranges from "../../../../packages/secret-redaction/test/networkRangeCases.json" with { type: "json" };
import { classifyIpAddress, UrlGuard } from "../urlGuard.ts";
import cases from "./urlGuardSsrfCases.json" with { type: "json" };

describe("linked personal browser SSRF defense", () => {
  const guard = new UrlGuard();
  const allowed = (url: string) => guard.checkUrl(url).allowed;

  it("blocks private, embedded and internal hosts, malformed URLs and obfuscated addresses", () => {
    expect([...cases.blocked, ...cases.malformed].filter(allowed)).toEqual([]);
    expect(["https://example.com/path", "https://docs.goat.si/"].filter((url) => !allowed(url))).toEqual([]);
  });

  it("agrees with the host and Desktop on every special-use address range", () => {
    const literal = (ip: string) => "http://" + (ip.includes(":") ? "[" + ip + "]" : ip) + "/";
    expect([...ranges.loopback, ...ranges.blocked].filter((ip) => classifyIpAddress(ip) === "public" || allowed(literal(ip)))).toEqual([]);
    expect(ranges.public.filter((ip) => classifyIpAddress(ip) !== "public" || !allowed(literal(ip)))).toEqual([]);
  });
});
