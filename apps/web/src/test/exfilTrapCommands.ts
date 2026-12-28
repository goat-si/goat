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
  readonly binaryFixtures: Map<string, { readonly body: Buffer; readonly contentType: string }>;
  readonly ports: ExfilTrapPorts;
  readonly fixturePort: number;
  readonly counters: Counters;
}

let trap: Trap | null = null;
/** One per test file: files run side by side, and one file's reset must not hide what another one caught. */
const officeTraps = new Map<string, Trap>();
const officeTrapOf = (context: { readonly testPath?: string | undefined }): Trap => {
  const found = officeTraps.get(context.testPath ?? "");
  if (found === undefined) throw new Error("startOfficeExfilTrap first");
  return found;
};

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
  const binaryFixtures = new Map<string, { readonly body: Buffer; readonly contentType: string }>();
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
    const binKey = /^\/bin\/([a-z0-9-]+\.[a-z0-9]+)/u.exec(request.url ?? "")?.[1];
    if (binKey !== undefined) {
      const bin = binaryFixtures.get(binKey);
      if (bin === undefined) {
        response.writeHead(404, { "access-control-allow-origin": "*" }).end();
        return;
      }
      response
        .writeHead(200, {
          "content-type": bin.contentType,
          "content-length": String(bin.body.byteLength),
          "x-content-type-options": "nosniff",
          "access-control-allow-origin": "*",
          "cache-control": "no-store",
        })
        .end(bin.body);
      return;
    }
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
  return { tcpServer, udpSocket, fixtureServer, sockets, fixtures, binaryFixtures, ports: { tcpPort, udpPort }, fixturePort, counters };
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

const serveBinaryExfilFixture: BrowserCommand<
  [name: string, ext: string, base64: string, contentType: string]
> = (context, name, ext, base64, contentType): string => {
  const officeTrap = officeTrapOf(context);
  if (!/^[a-z0-9-]+$/u.test(name) || !/^[a-z0-9]+$/u.test(ext)) {
    throw new Error("fixture name and ext must be lowercase alphanumeric");
  }
  const key = `${name}.${ext}`;
  officeTrap.binaryFixtures.set(key, { body: Buffer.from(base64, "base64"), contentType });
  return "http://127.0.0.1:" + officeTrap.fixturePort + "/bin/" + key;
};

const startOfficeExfilTrap: BrowserCommand<[]> = async (context): Promise<ExfilTrapPorts> => {
  const key = context.testPath ?? "";
  const officeTrap = officeTraps.get(key) ?? (await start());
  officeTraps.set(key, officeTrap);
  return officeTrap.ports;
};

const readOfficeExfilTrap: BrowserCommand<[]> = (context): ExfilTrapReading => {
  const officeTrap = officeTrapOf(context);
  return {
    tcp: officeTrap.counters.tcp,
    udp: officeTrap.counters.udp,
    lines: [...officeTrap.counters.lines],
  };
};

const resetOfficeExfilTrap: BrowserCommand<[]> = (context): void => {
  const officeTrap = officeTrapOf(context);
  officeTrap.counters.tcp = 0;
  officeTrap.counters.udp = 0;
  officeTrap.counters.lines = [];
};

const stopOfficeExfilTrap: BrowserCommand<[]> = async (context): Promise<void> => {
  const key = context.testPath ?? "";
  const current = officeTraps.get(key);
  officeTraps.delete(key);
  if (current === undefined) return;
  for (const socket of current.sockets) socket.destroy();
  await Promise.all([
    new Promise<void>((resolve) => current.tcpServer.close(() => resolve())),
    new Promise<void>((resolve) => current.fixtureServer.close(() => resolve())),
    new Promise<void>((resolve) => current.udpSocket.close(() => resolve())),
  ]);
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

/** Minimal Playwright Locator/FrameLocator surface exposed on Vitest's browser command context. */
interface ProbeLocator {
  last(): ProbeLocator;
  contentFrame(): ProbeFrameLocator;
  evaluate<R, A>(pageFunction: (element: Element, arg: A) => R, arg: A, options?: { timeout?: number }): Promise<R>;
  click(options?: { timeout?: number }): Promise<void>;
}

interface ProbeFrameLocator {
  locator(selector: string): ProbeLocator;
}

const DOC_VIEWER_PROBE_TIMEOUT_MS = 10_000;

/**
 * Locates the newest document viewer shell iframe through Vitest's test iframe locator instead of polling
 * `page.frames()` by URL. Sandboxed opaque-origin iframes (`sandbox="allow-scripts"`) run in an OOPIF whose
 * Playwright `FrameSession._initialize()` (`Page.getFrameTree` / `frameNavigated`) can lag behind Vitest's
 * WebSocket command channel under CI load, leaving `frame.url()` blank even after the viewer already rendered
 * and posted its blocked-scripts report. `locator(...).contentFrame()` resolves the OOPIF via `DOM.describeNode`
 * and waits for `<html data-goat-doc-viewer="1"> body` (which exists only after the head bootstrap script ran).
 */
function docViewerFrameLocator(context: unknown): ProbeFrameLocator {
  const iframe = (context as { readonly iframe: ProbeFrameLocator }).iframe;
  return iframe.locator('iframe[src*="/doc-viewer-shell.html"]').last().contentFrame();
}

function isPlaywrightTimeout(error: unknown): boolean {
  return error instanceof Error && (error.name === "TimeoutError" || error.message.includes("Timeout"));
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
  try {
    return await docViewerFrameLocator(context)
      .locator('html[data-goat-doc-viewer="1"] body')
      .evaluate(
        (body, imgSrc) => {
          const w = window as unknown as Record<string, unknown>;
          const apis: Record<string, string> = {};
          for (const name of [
            "RTCPeerConnection",
            "webkitRTCPeerConnection",
            "RTCDataChannel",
            "fetch",
            "WebSocket",
            "XMLHttpRequest",
            "EventSource",
            "Worker",
            "open",
          ]) {
            apis[name] = typeof w[name];
          }
          apis.sendBeacon = typeof navigator.sendBeacon;
          const img = document.createElement("img");
          img.src = imgSrc;
          body.appendChild(img);
          const links = Array.from(document.querySelectorAll("link"), (link) => link.getAttribute("rel"));
          return { origin: String(self.origin), text: (body as HTMLElement).innerText ?? "", apis, links };
        },
        trapUrl + "/probe.png",
        { timeout: DOC_VIEWER_PROBE_TIMEOUT_MS },
      );
  } catch (error) {
    if (isPlaywrightTimeout(error)) return null;
    throw error;
  }
};

/** A real (trusted) click on an element inside the newest viewer frame; false when there is no viewer frame. */
const clickInDocViewer: BrowserCommand<[selector: string]> = async (context, selector): Promise<boolean> => {
  try {
    await docViewerFrameLocator(context).locator(selector).click({ timeout: DOC_VIEWER_PROBE_TIMEOUT_MS });
    return true;
  } catch (error) {
    if (isPlaywrightTimeout(error)) return false;
    throw error;
  }
};

export const exfilTrapCommands = {
  startExfilTrap,
  serveExfilFixture,
  readExfilTrap,
  resetExfilTrap,
  stopExfilTrap,
  startOfficeExfilTrap,
  serveBinaryExfilFixture,
  readOfficeExfilTrap,
  resetOfficeExfilTrap,
  stopOfficeExfilTrap,
  probeDocViewer,
  clickInDocViewer,
};
