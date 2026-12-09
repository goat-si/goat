import { describe, expect, it } from "vitest";
import {
  MAX_DIRECT_ROUTES,
  MAX_MANUAL_DIRECT_ROUTES,
  classifyDirectCandidate,
  isTailnetCandidate,
  mergeDirectRoutes,
  parseManualDirectRoute,
} from "./directRoutes.ts";

describe("classifyDirectCandidate", () => {
  it("names Tailscale's CGNAT range, its ULA prefix and MagicDNS names tailnet", () => {
    expect(classifyDirectCandidate("100.64.0.1:47021")).toBe("tailnet");
    expect(classifyDirectCandidate("100.127.255.254:47021")).toBe("tailnet");
    expect(classifyDirectCandidate("[fd7a:115c:a1e0::9]:47021")).toBe("tailnet");
    expect(classifyDirectCandidate("[fd7a:115c:a1e0:ab12::1]:47022")).toBe("tailnet");
    expect(classifyDirectCandidate("studio.tail1234.ts.net:47021")).toBe("magicdns");
    expect(isTailnetCandidate("studio.tail1234.ts.net:47021")).toBe(true);
    expect(isTailnetCandidate("100.101.1.2:47021")).toBe(true);
  });

  it("names RFC 1918 and other ULA addresses lan, and refuses what the phone never dials", () => {
    expect(classifyDirectCandidate("192.168.1.20:47021")).toBe("lan");
    expect(classifyDirectCandidate("10.0.0.1:47021")).toBe("lan");
    expect(classifyDirectCandidate("172.16.4.4:47021")).toBe("lan");
    expect(classifyDirectCandidate("[fd00::1]:47021")).toBe("lan");
    expect(isTailnetCandidate("192.168.1.20:47021")).toBe(false);
    expect(classifyDirectCandidate("100.128.0.1:47021")).toBeNull();
    expect(classifyDirectCandidate("8.8.8.8:47021")).toBeNull();
    expect(classifyDirectCandidate("127.0.0.1:47021")).toBeNull();
    expect(classifyDirectCandidate("[2001:db8::1]:47021")).toBeNull();
    expect(classifyDirectCandidate("example.com:47021")).toBeNull();
    expect(classifyDirectCandidate("100.64.0.1")).toBeNull();
  });
});

describe("parseManualDirectRoute", () => {
  it("canonicalises IPv4, IPv6 and MagicDNS input and adds the default port", () => {
    expect(parseManualDirectRoute(" 100.101.1.2 ", 47021)).toEqual({ ok: true, route: "100.101.1.2:47021", kind: "tailnet" });
    expect(parseManualDirectRoute("192.168.0.7:47022", 47021)).toEqual({ ok: true, route: "192.168.0.7:47022", kind: "lan" });
    expect(parseManualDirectRoute("FD7A:115C:A1E0:0:0:0:0:9", 47021)).toEqual({
      ok: true,
      route: "[fd7a:115c:a1e0::9]:47021",
      kind: "tailnet",
    });
    expect(parseManualDirectRoute("[fd7a:115c:a1e0::9]:47022", 47021)).toEqual({
      ok: true,
      route: "[fd7a:115c:a1e0::9]:47022",
      kind: "tailnet",
    });
    expect(parseManualDirectRoute("Studio.Tail1234.TS.NET.", 47021)).toEqual({
      ok: true,
      route: "studio.tail1234.ts.net:47021",
      kind: "magicdns",
    });
    expect(parseManualDirectRoute("studio.tail1234.ts.net:47022", 47021)).toEqual({
      ok: true,
      route: "studio.tail1234.ts.net:47022",
      kind: "magicdns",
    });
  });

  it("says why it refuses an address", () => {
    const reason = (input: string) => {
      const result = parseManualDirectRoute(input, 47021);
      return result.ok ? null : result.reason;
    };
    expect(reason("   ")).toBe("empty");
    expect(reason("8.8.8.8")).toBe("public");
    expect(reason("[2001:db8::1]:47021")).toBe("public");
    expect(reason("100.128.0.1")).toBe("public");
    expect(reason("127.0.0.1")).toBe("loopback");
    expect(reason("::1")).toBe("loopback");
    expect(reason("169.254.1.1")).toBe("link-local");
    expect(reason("fe80::1")).toBe("link-local");
    expect(reason("fe80::1%en0")).toBe("zone");
    expect(reason("224.0.0.251")).toBe("multicast");
    expect(reason("0.0.0.0")).toBe("unspecified");
    expect(reason("100.101.1.2:0")).toBe("port");
    expect(reason("100.101.1.2:65536")).toBe("port");
    expect(reason("ts.net")).toBe("name");
    expect(reason("tail1234.ts.net")).toBe("name");
    expect(reason("studio.example.com")).toBe("name");
    expect(reason("stu_dio.tail1234.ts.net")).toBe("name");
    expect(reason(`${"a".repeat(64)}.tail1234.ts.net`)).toBe("name");
    expect(reason("ws://100.101.1.2:47021")).toBe("format");
    expect(reason("1.2.3")).toBe("format");
    expect(reason("256.1.1.1")).toBe("format");
    expect(reason("01.2.3.4")).toBe("format");
    expect(reason("fd7a::1::2")).toBe("format");
  });
});

describe("mergeDirectRoutes", () => {
  it("puts the routes added on this phone first, drops repeats and caps the list", () => {
    expect(mergeDirectRoutes(["100.64.0.2:47021"], ["100.64.0.2:47021", "192.168.1.2:47021"])).toEqual([
      "100.64.0.2:47021",
      "192.168.1.2:47021",
    ]);
    const many = Array.from({ length: 12 }, (_, i) => `10.0.0.${i + 1}:47021`);
    expect(mergeDirectRoutes(many.slice(0, MAX_MANUAL_DIRECT_ROUTES), many.slice(4))).toHaveLength(MAX_DIRECT_ROUTES);
  });
});
