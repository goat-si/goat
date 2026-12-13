// Node side of the document viewer exfiltration proof (BrowserDocumentFrame.exfil.browser.test.tsx), registered as
// vitest browser commands. A trap listens on loopback for anything a viewed document could send: every TCP connection
// (HTTP, WebSocket, preconnect) and every UDP datagram (STUN from WebRTC ICE gathering). A second server stands in for
// the host asset route and answers each fixture with the host's own text/html headers (HTML_CSP read from the Rust
// source, nosniff, CORS *), so the viewer under test gets what it gets from a real host.
import { createSocket, type Socket as UdpSocket } from "node:dgram";
import { readFileSync } from "node:fs";
import { createServer as createHttpServer, type Server as HttpServer } from "node:http";
import { createServer as createNetServer, type Server as NetServer, type Socket } from "node:net";
import type { BrowserCommand } from "vitest/node";

export interface ExfilTrapPorts {
  readonly tcpPort: number;
  readonly udpPort: number;
}

export interface ExfilTrapReading {
  readonly tcp: number;
  readonly udp: number;
  /** The first line each TCP connection sent (diagnostics for a failing run). */
  readonly lines: readonly string[];
}

interface Counters {
  tcp: number;
  udp: number;
  lines: string[];
}

interface Trap {
  readonly tcpServer: NetServer;
  readonly udpSocket: UdpSocket;
  readonly fixtureServer: HttpServer;
  readonly sockets: Set<Socket>;
  readonly fixtures: Map<string, string>;
  readonly ports: ExfilTrapPorts;
  readonly fixturePort: number;
  readonly counters: Counters;
}

let trap: Trap | null = null;

function hostHtmlCsp(): string {
  const source = readFileSync(new URL("../../../../crates/goat2-host-assets/src/assets/mod.rs", import.meta.url), "utf8");
  const match = /pub const HTML_CSP: &str = "([^"]+)";/u.exec(source);
  if (!match?.[1]) throw new Error("HTML_CSP not found in goat2-host-assets");
  return match[1];
}

function listen(server: NetServer | HttpServer): Promise<number> {
  return new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      if (address === null || typeof address === "string") reject(new Error("no port"));
      else resolve(address.port);
    });
  });
}

async function start(): Promise<Trap> {
  const sockets = new Set<Socket>();
  const fixtures = new Map<string, string>();
  const counters: Counters = { tcp: 0, udp: 0, lines: [] };
  const tcpServer = createNetServer((socket) => {
    counters.tcp += 1;
    sockets.add(socket);
    socket.once("data", (chunk) => {
      counters.lines.push(chunk.toString("latin1").split("\r\n", 1)[0] ?? "");
      socket.end("HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n");
    });
    socket.on("error", () => undefined);
    socket.on("close", () => sockets.delete(socket));
  });
  const udpSocket = createSocket("udp4");
  udpSocket.on("message", () => {
    counters.udp += 1;
  });
  const udpPort = await new Promise<number>((resolve) => udpSocket.bind(0, "127.0.0.1", () => resolve(udpSocket.address().port)));
  const csp = hostHtmlCsp();
  const fixtureServer = createHttpServer((request, response) => {
    const name = /^\/doc\/([a-z0-9-]+)\.html/u.exec(request.url ?? "")?.[1];
    const body = name === undefined ? undefined : fixtures.get(name);
    if (body === undefined) {
      response.writeHead(404, { "access-control-allow-origin": "*" }).end();
      return;
    }
    response
      .writeHead(200, {
        "content-type": "text/html; charset=utf-8",
        "content-security-policy": csp,
        "x-content-type-options": "nosniff",
        "access-control-allow-origin": "*",
        "cache-control": "no-store",
      })
      .end(body);
  });
  const tcpPort = await listen(tcpServer);
  const fixturePort = await listen(fixtureServer);
  return { tcpServer, udpSocket, fixtureServer, sockets, fixtures, ports: { tcpPort, udpPort }, fixturePort, counters };
}

const startExfilTrap: BrowserCommand<[]> = async (): Promise<ExfilTrapPorts> => {
  trap ??= await start();
  return trap.ports;
};

const serveExfilFixture: BrowserCommand<[name: string, html: string]> = (_context, name, html): string => {
  if (trap === null) throw new Error("startExfilTrap first");
  if (!/^[a-z0-9-]+$/u.test(name)) throw new Error("fixture names are lowercase words");
  trap.fixtures.set(name, html);
  return "http://127.0.0.1:" + trap.fixturePort + "/doc/" + name + ".html";
};

const readExfilTrap: BrowserCommand<[]> = (): ExfilTrapReading => {
  if (trap === null) throw new Error("startExfilTrap first");
  return { tcp: trap.counters.tcp, udp: trap.counters.udp, lines: [...trap.counters.lines] };
};

const resetExfilTrap: BrowserCommand<[]> = (): void => {
  if (trap === null) return;
  trap.counters.tcp = 0;
  trap.counters.udp = 0;
  trap.counters.lines = [];
};

const stopExfilTrap: BrowserCommand<[]> = async (): Promise<void> => {
  const current = trap;
  trap = null;
  if (current === null) return;
  for (const socket of current.sockets) socket.destroy();
  await Promise.all([
    new Promise<void>((resolve) => current.tcpServer.close(() => resolve())),
    new Promise<void>((resolve) => current.fixtureServer.close(() => resolve())),
    new Promise<void>((resolve) => current.udpSocket.close(() => resolve())),
  ]);
};

/** The Playwright frame of the newest document viewer shell, as the playwright provider's command context has it. */
interface ProbeFrame {
  url(): string;
  evaluate(expression: string): Promise<unknown>;
  click(selector: string): Promise<void>;
}

function docViewerFrame(context: unknown): ProbeFrame | undefined {
  const page = (context as { readonly page: { frames(): ProbeFrame[] } }).page;
  return page
    .frames()
    .filter((candidate) => candidate.url().includes("/doc-viewer-shell.html"))
    .at(-1);
}

export interface DocViewerProbe {
  readonly origin: string;
  readonly text: string;
  readonly apis: Readonly<Record<string, string>>;
  /** The rel of every <link> left in the viewed document. */
  readonly links: readonly (string | null)[];
}

/**
 * Runs inside the viewer frame's own world (as page script would, which the viewer never lets a document run): reads
 * which network APIs are left, what the frame shows, and tries one more load toward the trap, which must stay blocked
 * and counted. null when no viewer shell frame exists.
 */
const probeDocViewer: BrowserCommand<[trapUrl: string]> = async (context, trapUrl): Promise<DocViewerProbe | null> => {
  const frame = docViewerFrame(context);
  if (frame === undefined) return null;
  const expression =
    "(() => { const w = window; const apis = {};" +
    ' for (const name of ["RTCPeerConnection", "webkitRTCPeerConnection", "RTCDataChannel", "fetch", "WebSocket", "XMLHttpRequest", "EventSource", "Worker", "open"]) apis[name] = typeof w[name];' +
    " apis.sendBeacon = typeof navigator.sendBeacon;" +
    ' const img = document.createElement("img"); img.src = ' +
    JSON.stringify(trapUrl + "/probe.png") +
    "; document.body.appendChild(img);" +
    ' const links = Array.from(document.querySelectorAll("link"), (link) => link.getAttribute("rel"));' +
    ' return { origin: String(self.origin), text: document.body ? document.body.innerText : "", apis, links }; })()';
  return (await frame.evaluate(expression)) as DocViewerProbe;
};

/** A real (trusted) click on an element inside the newest viewer frame; false when there is no viewer frame. */
const clickInDocViewer: BrowserCommand<[selector: string]> = async (context, selector): Promise<boolean> => {
  const frame = docViewerFrame(context);
  if (frame === undefined) return false;
  await frame.click(selector);
  return true;
};

export const exfilTrapCommands = {
  startExfilTrap,
  serveExfilFixture,
  readExfilTrap,
  resetExfilTrap,
  stopExfilTrap,
  probeDocViewer,
  clickInDocViewer,
};
