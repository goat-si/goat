import * as NodeNet from "node:net";
import { describe, expect, it } from "vitest";
import {
  classifyIpAddress,
  isAllowedEgressHost,
  isAllowedNavigationUrl,
  isAllowedSubrequest,
  resolveAllowedAddresses,
  startEgressPolicyProxy,
} from "../src/egressPolicy.ts";

async function socks5Connect(
  proxyPort: number,
  targetHost: string,
  targetPort: number,
): Promise<{ readonly rep: number; readonly socket: NodeNet.Socket }> {
  return new Promise((resolve, reject) => {
    const socket = NodeNet.connect(proxyPort, "127.0.0.1");
    let stage: "greeting" | "connect" = "greeting";
    let buf: Buffer = Buffer.alloc(0);

    socket.once("error", reject);
    socket.once("connect", () => {
      // VER=5, NMETHODS=1, METHOD=0 (no auth)
      socket.write(Buffer.from([5, 1, 0]));
    });
    socket.on("data", (chunk: Buffer) => {
      buf = Buffer.concat([buf, chunk]);
      if (stage === "greeting") {
        if (buf.length < 2) return;
        if (buf[0] !== 5 || buf[1] !== 0) {
          socket.destroy();
          reject(new Error(`Unexpected SOCKS5 greeting reply: ${buf.toString("hex")}`));
          return;
        }
        buf = buf.subarray(2);
        stage = "connect";
        const hostBytes = Buffer.from(targetHost, "latin1");
        const req = Buffer.alloc(7 + hostBytes.length);
        req[0] = 5; // VER
        req[1] = 1; // CONNECT
        req[2] = 0; // RSV
        req[3] = 3; // ATYP=DOMAINNAME
        req[4] = hostBytes.length;
        hostBytes.copy(req, 5);
        req.writeUInt16BE(targetPort, 5 + hostBytes.length);
        socket.write(req);
        return;
      }
      if (buf.length < 10) return;
      const rep = buf[1] ?? 0xff;
      socket.off("error", reject);
      resolve({ rep, socket });
    });
  });
}

describe("egressPolicy", () => {
  it("refuses cloud metadata hostnames and private/link-local/alternate-encoded IPs in URL validation", () => {
    const blockedUrls = [
      "http://169.254.169.254/latest/meta-data/",
      "https://169.254.169.254/computeMetadata/v1/",
      "http://169.254.170.2/v2/credentials",
      "http://0xa9fea9fe/latest/meta-data/",
      "http://2852039166/latest/meta-data/",
      "http://0251.0376.0251.0376/latest/meta-data/",
      "http://[::ffff:169.254.169.254]/latest/meta-data/",
      "http://[::ffff:a9fe:a9fe]/latest/meta-data/",
      "http://[fd00:ec2::254]/latest/meta-data/",
      "http://[fe80::1]/",
      "http://100.100.100.200/latest/meta-data/",
      "http://10.0.0.1/internal",
      "http://172.16.0.1/internal",
      "http://192.168.1.1/router",
      "http://0.0.0.0:3873/health",
      "http://[::]/health",
      "http://[64:ff9b::169.254.169.254]/",
      "http://[2002:a9fe:a9fe::1]/",
      "http://metadata.google.internal/computeMetadata/v1/",
      "http://METADATA.GOOGLE.INTERNAL./computeMetadata/v1/",
      "http://metadata.goog/",
      "http://metadata/",
      "http://instance-data/latest/meta-data/",
      "http://instance-data.ec2.internal/latest/meta-data/",
    ];
    for (const url of blockedUrls) {
      expect(isAllowedNavigationUrl(url), `expected blocked: ${url}`).toBe(false);
    }

    expect(isAllowedNavigationUrl("https://example.com/")).toBe(true);
    expect(isAllowedNavigationUrl("http://127.0.0.1:3000/")).toBe(true);
    expect(isAllowedNavigationUrl("http://localhost:5173/")).toBe(true);
    expect(isAllowedNavigationUrl("http://[::1]:8080/")).toBe(true);
    expect(isAllowedNavigationUrl("http://127.0.0.1:3000/", { allowLoopback: false })).toBe(false);
    expect(isAllowedNavigationUrl("http://localhost:5173/", { allowLoopback: false })).toBe(false);
  });

  it("classifies IPv4, IPv6, IPv4-mapped, NAT64, and 6to4 addresses strictly", () => {
    expect(classifyIpAddress("93.184.216.34", 4)).toBe("public");
    expect(classifyIpAddress("127.0.0.1", 4)).toBe("loopback");
    expect(classifyIpAddress("::1", 6)).toBe("loopback");
    expect(classifyIpAddress("::ffff:127.0.0.1", 6)).toBe("loopback");
    expect(classifyIpAddress("169.254.169.254", 4)).toBe("blocked");
    expect(classifyIpAddress("::ffff:169.254.169.254", 6)).toBe("blocked");
    expect(classifyIpAddress("fd00:ec2::254", 6)).toBe("blocked");
    expect(classifyIpAddress("fe80::1", 6)).toBe("blocked");
    expect(classifyIpAddress("64:ff9b::169.254.169.254", 6)).toBe("blocked");
    expect(classifyIpAddress("64:ff9b::127.0.0.1", 6)).toBe("blocked");
    expect(classifyIpAddress("64:ff9b::93.184.216.34", 6)).toBe("public");
    expect(classifyIpAddress("2002:0a00:0001::1", 6)).toBe("blocked");
    expect(isAllowedEgressHost("metadata.google.internal")).toBe(false);
  });

  it("rejects DNS rebinding to metadata, private IPs, and non-localhost loopback", async () => {
    // External domain resolving to metadata IP
    expect(
      await resolveAllowedAddresses("evil.example", {
        lookup: async () => [{ address: "169.254.169.254", family: 4 }],
      }),
    ).toBeNull();

    // Mixed answer (one public, one metadata) -> entire answer rejected
    expect(
      await resolveAllowedAddresses("mixed.example", {
        lookup: async () => [
          { address: "93.184.216.34", family: 4 },
          { address: "169.254.169.254", family: 4 },
        ],
      }),
    ).toBeNull();

    // External domain resolving to loopback (DNS rebinding against localhost/goat2-host) -> rejected!
    expect(
      await resolveAllowedAddresses("rebind.attacker.example", {
        allowLoopback: true,
        lookup: async () => [{ address: "127.0.0.1", family: 4 }],
      }),
    ).toBeNull();
    expect(
      await resolveAllowedAddresses("rebind6.attacker.example", {
        allowLoopback: true,
        lookup: async () => [{ address: "::1", family: 6 }],
      }),
    ).toBeNull();

    // Explicit localhost resolving to loopback -> allowed when allowLoopback is true
    expect(
      await resolveAllowedAddresses("localhost", {
        allowLoopback: true,
        lookup: async () => [{ address: "127.0.0.1", family: 4 }],
      }),
    ).toEqual([{ address: "127.0.0.1", family: 4 }]);

    // Public domain resolving to public IP -> allowed
    expect(
      await resolveAllowedAddresses("example.com", {
        lookup: async () => [{ address: "93.184.216.34", family: 4 }],
      }),
    ).toEqual([{ address: "93.184.216.34", family: 4 }]);
  });

  it("blocks cross-origin subrequests from public or data: pages to loopback and metadata", () => {
    expect(isAllowedSubrequest("http://169.254.169.254/latest/meta-data", "http://127.0.0.1:3000/")).toBe(false);
    expect(isAllowedSubrequest("http://127.0.0.1:3873/health", "https://evil.example/")).toBe(false);
    expect(isAllowedSubrequest("http://localhost:3873/health", "data:text/html,<h1>hi</h1>")).toBe(false);
    expect(isAllowedSubrequest("http://127.0.0.1:3000/api", "http://127.0.0.1:3000/app")).toBe(true);
    expect(isAllowedSubrequest("https://cdn.example.com/app.js", "https://example.com/")).toBe(true);
  });

  it("SOCKS5 policy proxy refuses metadata/private/rebinding hosts and connects to allowed loopback", async () => {
    const echoServer = NodeNet.createServer((sock) => {
      sock.on("data", (d) => sock.write(d));
    });
    await new Promise<void>((resolve) => echoServer.listen(0, "127.0.0.1", resolve));
    const echoAddr = echoServer.address();
    const echoPort = typeof echoAddr === "object" && echoAddr !== null ? echoAddr.port : 0;

    let lookupCalls = 0;
    const proxy = await startEgressPolicyProxy({
      allowLoopback: true,
      lookup: async (host) => {
        lookupCalls += 1;
        if (host === "metadata-alias.test") return [{ address: "169.254.169.254", family: 4 }];
        if (host === "private-alias.test") return [{ address: "10.0.0.5", family: 4 }];
        if (host === "rebind-loopback.test") return [{ address: "127.0.0.1", family: 4 }];
        if (host === "localhost") return [{ address: "127.0.0.1", family: 4 }];
        return [];
      },
    });

    try {
      for (const blockedHost of [
        "169.254.169.254",
        "metadata.google.internal",
        "metadata-alias.test",
        "private-alias.test",
        "rebind-loopback.test",
        "10.0.0.1",
        "fd00:ec2::254",
      ]) {
        const res = await socks5Connect(proxy.port, blockedHost, 80);
        expect(res.rep, `expected SOCKS5 ruleset refusal (2) for ${blockedHost}`).toBe(2);
        res.socket.destroy();
      }
      expect(lookupCalls).toBeGreaterThanOrEqual(3);

      // Allowed explicit loopback succeeds and tunnels data
      const ok = await socks5Connect(proxy.port, "127.0.0.1", echoPort);
      expect(ok.rep).toBe(0);
      const echoed = await new Promise<string>((resolve, reject) => {
        ok.socket.once("error", reject);
        ok.socket.once("data", (d) => resolve(d.toString("utf8")));
        ok.socket.write("ping-proxy");
      });
      expect(echoed).toBe("ping-proxy");
      ok.socket.destroy();
    } finally {
      await proxy.close();
      await new Promise<void>((resolve) => echoServer.close(() => resolve()));
    }
  });

  it("SOCKS5 policy proxy enforces connection-time authorizeLoopback gate dynamically", async () => {
    const echoServer = NodeNet.createServer((sock) => {
      sock.on("data", (d) => sock.write(d));
    });
    await new Promise<void>((resolve) => echoServer.listen(0, "127.0.0.1", resolve));
    const echoAddr = echoServer.address();
    const echoPort = typeof echoAddr === "object" && echoAddr !== null ? echoAddr.port : 0;

    let loopbackAuthorized = false;
    const proxy = await startEgressPolicyProxy({
      allowLoopback: true,
      authorizeLoopback: () => loopbackAuthorized,
    });
    try {
      // Denied at TCP connection time while authorizeLoopback returns false
      const d1 = await socks5Connect(proxy.port, "127.0.0.1", echoPort);
      expect(d1.rep).toBe(2);
      d1.socket.destroy();
      const d2 = await socks5Connect(proxy.port, "localhost", echoPort);
      expect(d2.rep).toBe(2);
      d2.socket.destroy();

      // Allowed only once authorized
      loopbackAuthorized = true;
      const ok = await socks5Connect(proxy.port, "127.0.0.1", echoPort);
      expect(ok.rep).toBe(0);
      ok.socket.destroy();
    } finally {
      await proxy.close();
      await new Promise<void>((resolve) => echoServer.close(() => resolve()));
    }
  });
});
