#!/usr/bin/env node
// A local stand-in for the Office pack release, to prove the desktop download before anything is published. It serves the folder
// that `office-packs.ts assets <dir>` writes, at the paths GitHub uses (/<tag>/<asset>), on loopback only.
//
//   node scripts/release/office-packs.ts assets <dir>
//   node scripts/office-pack-stand-in.ts <dir> [port]
//   GOAT2_OFFICE_PACK_BASE_URL=http://127.0.0.1:<port> <a Dev build>
//
// GET /__mode/<ok|cut|tamper|offline|missing> changes how the next files are answered; GET /__requests lists what was asked for.
import { readFile } from "node:fs/promises";
import { createServer, type Server } from "node:http";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const MODES = ["ok", "cut", "tamper", "offline", "missing"] as const;
type Mode = (typeof MODES)[number];

export function createOfficePackStandIn(dir: string): Server {
  let mode: Mode = "ok";
  const requests: { readonly path: string; readonly range: string | null }[] = [];
  return createServer((req, res) => {
    void (async () => {
      const path = new URL(req.url ?? "/", "http://127.0.0.1").pathname;
      const wanted = MODES.find((entry) => path === `/__mode/${entry}`);
      if (wanted !== undefined) {
        mode = wanted;
        res.end(mode);
        return;
      }
      if (path === "/__requests") {
        res.setHeader("content-type", "application/json");
        res.end(JSON.stringify(requests));
        return;
      }
      const match = /^\/(office-pack-[a-z]+-[0-9a-f]{16})\/([0-9a-f]{64}\.(?:gz|bin))$/u.exec(path);
      requests.push({ path, range: req.headers.range ?? null });
      if (mode === "offline") {
        req.socket.destroy();
        return;
      }
      const [, tag, name] = match ?? [];
      const body = tag === undefined || name === undefined || mode === "missing" ? null : await readFile(join(dir, tag, name)).catch(() => null);
      if (body === null) {
        res.statusCode = 404;
        res.end();
        return;
      }
      const start = Number(/^bytes=(\d+)-$/u.exec(req.headers.range ?? "")?.[1] ?? 0);
      let rest = body.subarray(start);
      if (start > 0) {
        res.statusCode = 206;
        res.setHeader("content-range", `bytes ${start}-${body.length - 1}/${body.length}`);
      }
      if (mode === "tamper") {
        rest = Buffer.from(rest);
        const at = rest.length >> 1;
        rest[at] = (rest[at] ?? 0) ^ 0xff;
      }
      res.setHeader("content-length", String(rest.length));
      if (mode === "cut") {
        // Send half, then drop the connection, as a lost network does.
        res.write(rest.subarray(0, rest.length >> 1), () => setTimeout(() => req.socket.destroy(), 200));
        return;
      }
      res.end(rest);
    })().catch(() => req.socket.destroy());
  });
}

if (process.argv[1] !== undefined && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [dir, port = "4179"] = process.argv.slice(2);
  if (dir === undefined) {
    process.stderr.write("Usage: office-pack-stand-in.ts <dir> [port]\n");
    process.exitCode = 1;
  } else {
    createOfficePackStandIn(resolve(dir)).listen(Number(port), "127.0.0.1", () => process.stdout.write(`http://127.0.0.1:${port}\n`));
  }
}
