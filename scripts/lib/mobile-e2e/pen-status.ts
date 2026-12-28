// One status question to the Pen node of the paired mobile E2E's scratch host (scripts/mobile-paired-e2e.ts).
import * as net from "node:net";

/** The most a status reply may be (the control socket's one-line limit, 64 KiB). */
const MAX_STATUS_LINE = 64 * 1024;

/**
 * Collects stream chunks until the one that carries a newline, then returns the first line (joined once, so no text is
 * rebuilt per chunk). Undefined while the line is incomplete; throws once it grows past `max` without a newline.
 */
export function firstLineCollector(max: number = MAX_STATUS_LINE): (chunk: string) => string | undefined {
  const parts: string[] = [];
  let size = 0;
  return (chunk) => {
    parts.push(chunk);
    size += chunk.length;
    if (!chunk.includes("\n")) {
      if (size > max) throw new Error("status line is longer than " + max + " characters");
      return undefined;
    }
    const text = parts.join("");
    return text.slice(0, text.indexOf("\n"));
  };
}

/** One `{"op":"status"}` on the Pen node's control socket: read-only, answered to any client. */
export function controlStatus(socket: string, timeoutMs = 5000): Promise<Record<string, unknown>> {
  return new Promise((resolve, reject) => {
    const c = net.createConnection(socket);
    const collect = firstLineCollector();
    const timer = setTimeout(() => { c.destroy(); reject(new Error("no status from " + socket + " within " + timeoutMs + " ms")); }, timeoutMs);
    const done = (f: () => void) => { clearTimeout(timer); c.destroy(); f(); };
    c.setEncoding("utf8");
    c.once("connect", () => c.write('{"op":"status"}\n'));
    c.on("data", (chunk: string) => {
      try {
        const line = collect(chunk);
        if (line === undefined) return;
        const reply = JSON.parse(line) as Record<string, unknown>;
        done(() => resolve(reply));
      } catch (e) {
        done(() => reject(e as Error));
      }
    });
    c.once("error", (e) => done(() => reject(e)));
  });
}
