// Plain-Node stand-in for Electron's ASAR fs hook, for updater tests on machines without the Electron binary.
// Like Electron it patches node:fs/promises (lstat, stat, readdir, open) so an .asar archive reads as a folder of its
// entries, keeps the unpatched module reachable as require("original-fs"), and sets process.versions.electron.
// Load it with node --import before the module under test. updaterAsarFs.test.ts also runs the same checks in a real
// Electron process (ELECTRON_RUN_AS_NODE) when the binary is installed.
import fs from "node:fs";
import Module, { syncBuiltinESMExports } from "node:module";
import { readAsarHeader } from "../../scripts/pack-app-asar.ts";

const originalPromises = { ...fs.promises };
const originalFs = { ...fs, promises: originalPromises };

function errno(code, syscall, path) {
  return Object.assign(new Error(code + ": " + syscall + " '" + path + "'"), { code, syscall, path });
}

/** The archive entry a path names, or null when the path does not go through a real .asar file. */
function locate(path, syscall) {
  if (typeof path !== "string") return null;
  const match = /^(.*?\.asar)(?:\/(.*))?$/u.exec(path);
  if (match === null) return null;
  let archiveInfo;
  try {
    archiveInfo = originalFs.lstatSync(match[1]);
  } catch {
    return null;
  }
  if (!archiveInfo.isFile()) return null;
  const { header, headerSize } = readAsarHeader(match[1]);
  let node = header;
  for (const part of (match[2] ?? "").split("/").filter((p) => p.length > 0)) {
    node = node.files?.[part];
    if (node === undefined) throw errno("ENOENT", syscall, path);
  }
  return { archive: match[1], archiveInfo, node, base: headerSize };
}

function entryStats(found) {
  const isDir = "files" in found.node;
  const stats = Object.create(Object.getPrototypeOf(found.archiveInfo));
  Object.assign(stats, found.archiveInfo, { mode: (isDir ? 0o040000 : 0o100000) | 0o644, size: isDir ? 0 : found.node.size });
  return stats;
}

function dirent(name, parentPath, node) {
  const isDir = "files" in node;
  return {
    name,
    parentPath,
    path: parentPath,
    isDirectory: () => isDir,
    isFile: () => !isDir,
    isSymbolicLink: () => false,
    isBlockDevice: () => false,
    isCharacterDevice: () => false,
    isFIFO: () => false,
    isSocket: () => false,
  };
}

function entryBytes(found) {
  const start = found.base + Number(found.node.offset);
  return originalFs.readFileSync(found.archive).subarray(start, start + found.node.size);
}

for (const name of ["lstat", "stat"]) {
  fs.promises[name] = async (path, options) => {
    const found = locate(path, name);
    return found === null ? originalPromises[name](path, options) : entryStats(found);
  };
}

fs.promises.readdir = async (path, options) => {
  const found = locate(path, "scandir");
  if (found === null) return originalPromises.readdir(path, options);
  if (!("files" in found.node)) throw errno("ENOTDIR", "scandir", path);
  const names = Object.keys(found.node.files);
  const withTypes = typeof options === "object" && options !== null && options.withFileTypes === true;
  return withTypes ? names.map((name) => dirent(name, path, found.node.files[name])) : names;
};

fs.promises.open = async (path, flags, mode) => {
  const found = locate(path, "open");
  if (found === null) return originalPromises.open(path, flags, mode);
  if ("files" in found.node) throw errno("EISDIR", "open", path);
  const bytes = entryBytes(found);
  let position = 0;
  return {
    async read(buffer, offset = 0, length = buffer.length - offset, at = null) {
      const from = at ?? position;
      const count = Math.max(0, Math.min(length, bytes.length - from));
      bytes.copy(buffer, offset, from, from + count);
      if (at === null) position += count;
      return { bytesRead: count, buffer };
    },
    async readFile() {
      return Buffer.from(bytes);
    },
    async stat() {
      return entryStats(found);
    },
    async close() {},
  };
};

syncBuiltinESMExports();

const load = Module._load;
Module._load = function loadWithOriginalFs(request, parent, isMain) {
  if (request === "original-fs") return originalFs;
  return load.call(this, request, parent, isMain);
};

Object.defineProperty(process.versions, "electron", { value: "0.0.0-asar-hook-test", enumerable: true, configurable: true });
