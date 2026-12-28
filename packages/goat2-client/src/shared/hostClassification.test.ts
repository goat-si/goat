import { describe, expect, it } from "vitest";

import { trimEndChars } from "./linearText.ts";
import { seededTextCases } from "./__tests__/seededTextCases.ts";
import { isPublicFaviconHost, normalizeHostname } from "./hostClassification.ts";

const ORIGINAL_TRAILING_DOTS = /\.+$/u;

function originalNormalizeHostname(host: string): string {
  return host.toLowerCase().replace(/^\[|\]$/g, "").replace(ORIGINAL_TRAILING_DOTS, "");
}

describe("normalizeHostname linear trailing-dot trim", () => {
  it("matches the original regex on fixed and seeded inputs", () => {
    const fixed = [
      "",
      ".",
      "...",
      "example.com",
      "Example.COM...",
      "[::1]...",
      "[HOST.]",
      "host.\u0001",
      "høst.🌐...",
    ];
    const random = seededTextCases(0x1234abcd, ["a", "Z", "0", "[", "]", ".", ":", "é", "🌐"]);
    for (const host of [...fixed, ...random]) {
      expect(normalizeHostname(host), JSON.stringify(host)).toBe(originalNormalizeHostname(host));
    }
  });

  it("visits a linear number of characters on hostile trailing runs", () => {
    for (const hostile of [".".repeat(65_000), ".".repeat(65_000) + "\u0001"]) {
      const meter = { steps: 0 };
      expect(trimEndChars(hostile, ".", meter)).toBe(hostile.endsWith("\u0001") ? hostile : "");
      expect(meter.steps).toBeLessThanOrEqual(hostile.length + 1);
    }
  });
});

describe("isPublicFaviconHost", () => {
  it("treats public hosts as public", () => {
    for (const host of [
      "github.com",
      "www.google.com",
      "example.com",
      "sub.domain.example.co.uk",
      "8.8.8.8",
      "1.1.1.1",
      "100.200.1.1",
      "172.32.0.1",
      "192.167.1.1",
      "11.0.0.1",
    ]) {
      expect(isPublicFaviconHost(host), host).toBe(true);
    }
  });

  it("detects private IPv4 ranges", () => {
    for (const host of [
      "0.0.0.0",
      "10.0.0.1",
      "10.255.255.255",
      "127.0.0.1",
      "192.168.1.10",
      "172.16.0.1",
      "172.31.255.255",
      "169.254.1.1",
    ]) {
      expect(isPublicFaviconHost(host), host).toBe(false);
    }
  });

  it("detects the Tailscale 100.64.0.0/10 range", () => {
    for (const host of ["100.64.0.1", "100.100.100.100", "100.126.17.15", "100.127.255.255"]) {
      expect(isPublicFaviconHost(host), host).toBe(false);
    }
    expect(isPublicFaviconHost("100.63.255.255")).toBe(true);
    expect(isPublicFaviconHost("100.128.0.1")).toBe(true);
  });

  it("detects private host names and suffixes", () => {
    for (const host of [
      "localhost",
      "air",
      "printer.local",
      "localhost.localdomain",
      "api.internal",
      "router.home.arpa",
      "home.arpa",
      "box.tailnet.ts.net",
      "AIR.TAILE8BEA7.TS.NET",
    ]) {
      expect(isPublicFaviconHost(host), host).toBe(false);
    }
  });

  it("detects private IPv6 addresses", () => {
    for (const host of ["::1", "[::1]", "fd00::1", "fc00::1", "fe80::1", "FD12:3456::1"]) {
      expect(isPublicFaviconHost(host), host).toBe(false);
    }
    expect(isPublicFaviconHost("2606:4700:4700::1111")).toBe(true);
  });

  it("detects IPv4-mapped IPv6 addresses in both spellings", () => {
    for (const host of [
      "::ffff:192.168.1.10",
      "::ffff:10.0.0.1",
      "::ffff:100.126.17.15",
      "[::ffff:192.168.1.10]",
      "::ffff:c0a8:010a",
      "::ffff:a00:1",
    ]) {
      expect(isPublicFaviconHost(host), host).toBe(false);
    }
    expect(isPublicFaviconHost("::ffff:8.8.8.8")).toBe(true);
    expect(isPublicFaviconHost("::ffff:808:808")).toBe(true);
  });

  it("ignores a trailing DNS root label", () => {
    for (const host of [
      "localhost.",
      "printer.local.",
      "api.internal.",
      "box.tailnet.ts.net.",
      "air.",
    ]) {
      expect(isPublicFaviconHost(host), host).toBe(false);
    }
    expect(isPublicFaviconHost("github.com.")).toBe(true);
  });

  it("detects names under .localhost", () => {
    for (const host of ["app.localhost", "api.app.localhost", "APP.LOCALHOST"]) {
      expect(isPublicFaviconHost(host), host).toBe(false);
    }
  });

  it("treats an empty host as private", () => {
    expect(isPublicFaviconHost("")).toBe(false);
    expect(isPublicFaviconHost("   ")).toBe(false);
  });

  it("rejects malformed IPv4 text as a public host", () => {
    expect(isPublicFaviconHost("10.0.0.999")).toBe(true);
    expect(isPublicFaviconHost("10.0.0")).toBe(true);
  });
});
