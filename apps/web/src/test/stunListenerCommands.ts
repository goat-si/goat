// Node side of the child-frame WebRTC proof (src/artifacts/sandboxChildFrame.browser.test.ts), registered as vitest browser
// commands. Every vector gets a loopback UDP listener of its own, standing in for a STUN server, so a late packet is
// always counted against the vector that sent it. A small HTTP server stands in for the host's artifact and html.render
// routes: the page starts with the script text the host includes (crates/goat2-host-assets/src/assets), has the host's
// HTML_CSP header and arrives in two parts with a pause between them, as a slow response would.
import { createSocket, type Socket } from "node:dgram";
import { readFileSync } from "node:fs";
import { createServer, type Server } from "node:http";
import type { BrowserCommand } from "vitest/node";

const ASSETS = new URL("../../../../crates/goat2-host-assets/src/assets/", import.meta.url);
/** Long enough that the parser yields and runs the first part before the second arrives. */
const SECOND_PART_DELAY_MS = 120;

export type HostPageKind = "artifact" | "html-render";

const listeners = new Map<number, { readonly socket: Socket; packets: number }>();
const pages = new Map<string, readonly [string, string]>();
let server: Server | null = null;

function asset(name: string): string {
  return readFileSync(new URL(name, ASSETS), "utf8");
}

function hostHtmlCsp(): string {
  const match = /pub const HTML_CSP: &str = "([^"]+)";/u.exec(asset("mod.rs"));
  if (!match?.[1]) throw new Error("HTML_CSP not found in goat2-host-assets");
  return match[1];
}

/** Binds one listener per vector and returns their ports in order. */
const openStunListeners: BrowserCommand<[count: number]> = async (_context, count): Promise<number[]> => {
  const ports: number[] = [];
  for (let index = 0; index < count; index += 1) {
    const socket = createSocket("udp4");
    const port = await new Promise<number>((resolve, reject) => {
      socket.once("error", reject);
      socket.bind(0, "127.0.0.1", () => resolve(socket.address().port));
    });
    const listener = { socket, packets: 0 };
    socket.on("message", () => {
      listener.packets += 1;
    });
    listeners.set(port, listener);
    ports.push(port);
  }
  return ports;
};

const readStunListeners: BrowserCommand<[ports: number[]]> = (_context, ports): number[] =>
  ports.map((port) => {
    const listener = listeners.get(port);
    if (listener === undefined) throw new Error("no listener on that port");
    return listener.packets;
  });

/** Serves an author page the way the host does and returns its URL. The author text is already neutralized. */
const serveSandboxHostPage: BrowserCommand<[name: string, kind: HostPageKind, first: string, second: string]> = async (
  _context,
  name,
  kind,
  first,
  second,
): Promise<string> => {
  if (!/^[a-z0-9-]+$/u.test(name)) throw new Error("page names are lowercase words");
  const csp = hostHtmlCsp();
  server ??= await new Promise<Server>((resolve, reject) => {
    const created = createServer((request, response) => {
      const parts = pages.get((request.url ?? "").slice(1));
      if (parts === undefined) {
        response.writeHead(404).end();
        return;
      }
      response.writeHead(200, {
        "content-type": "text/html; charset=utf-8",
        "content-security-policy": csp,
        "x-content-type-options": "nosniff",
        "cache-control": "no-store",
      });
      response.write(parts[0]);
      // discipline-allow: test-fixed-sleep the pause is the slow response under test, nothing waits on it
      setTimeout(() => response.end(parts[1]), SECOND_PART_DELAY_MS);
    });
    created.once("error", reject);
    created.listen(0, "127.0.0.1", () => resolve(created));
  });
  const address = server.address();
  if (address === null || typeof address === "string") throw new Error("no port");
  const lockdown = "<script>" + asset("sandbox_lockdown.js") + "</script>";
  const head = kind === "html-render" ? "<html><head>" + asset("html_bootstrap.html") + "</head>" : "";
  pages.set(name, ["<!doctype html>" + lockdown + head + first, second]);
  return "http://127.0.0.1:" + address.port + "/" + name;
};

const closeStunListeners: BrowserCommand<[]> = async (): Promise<void> => {
  const open = [...listeners.values()];
  listeners.clear();
  pages.clear();
  const http = server;
  server = null;
  http?.closeAllConnections();
  await Promise.all([
    ...open.map(({ socket }) => new Promise<void>((resolve) => socket.close(() => resolve()))),
    new Promise<void>((resolve) => (http === null ? resolve() : http.close(() => resolve()))),
  ]);
};

export const stunListenerCommands = { openStunListeners, readStunListeners, serveSandboxHostPage, closeStunListeners };
