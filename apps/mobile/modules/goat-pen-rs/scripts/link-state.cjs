"use strict";
// Whether this build links goat-pen-rs (the phone's Rust library, crates/goat2-client-ffi) and whether its native
// artifacts match the sources. One implementation for the prebuild plugin (plugins/withGoatPenRs.cjs), the release
// scripts (scripts/mobile-testflight.ts, scripts/android-build.sh) and scripts/build-goat-pen-rs.sh, which writes the
// stamps this file checks.
//
//   node link-state.cjs fingerprint                      # the sources' fingerprint
//   node link-state.cjs mode                             # auto, required or off (GOAT_MOBILE_LINK_PEN_RS, ..._REQUIRE_...)
//   node link-state.cjs write-stamp ios|android [abi...] # after a successful build
//   node link-state.cjs status ios|android               # JSON; exit 0 when ready, 1 otherwise
//   node link-state.cjs decide ios|android               # JSON decision for this environment; exit 2 when strict mode fails

const crypto = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");

const MODULE_NAME = "goat-pen-rs";
const MODULE_DIR = path.resolve(__dirname, "..");
const REPO_ROOT = path.resolve(MODULE_DIR, "..", "..", "..", "..");
const STAMP_SCHEMA = 1;

/** Every ABI the app ships (withAndroidReleasePerf.cjs, reactNativeArchitectures). */
const DEFAULT_ANDROID_ABIS = ["armeabi-v7a", "arm64-v8a", "x86", "x86_64"];

/**
 * The repository files the native artifacts and their bindings are built from. The crates are goat2-client-ffi and
 * every workspace crate it depends on (link-state.test.ts checks this list against cargo metadata).
 */
const FINGERPRINT_CRATES = [
  "crates/goat2-client-ffi",
  "crates/goat2-client-core",
  "crates/goat2-client-cache",
  "crates/goat2-client-markdown",
];
const FINGERPRINT_FILES = [
  "Cargo.toml",
  "Cargo.lock",
  "rust-toolchain.toml",
  "apps/mobile/modules/goat-pen-rs/scripts/build-goat-pen-rs.sh",
  "apps/mobile/modules/goat-pen-rs/scripts/generate-bindings.sh",
];
/** Per crate: the manifest, build inputs and src/ (tests, benches and docs do not reach the library). */
const CRATE_TOP_FILES = ["Cargo.toml", "build.rs", "uniffi.toml"];

/** The generated files each platform compiles (generate-bindings.sh). */
const BINDINGS = {
  ios: ["GoatClientCore.swift", "GoatClientCoreFFI.h", "GoatClientCoreFFI.modulemap"],
  android: ["expo/modules/goatpenrs/core/goat_client_core.kt"],
};
const IOS_SLICES = ["ios-arm64", "ios-arm64-simulator"];

function paths(moduleDir = MODULE_DIR) {
  return {
    generated: path.join(moduleDir, "generated"),
    xcframework: path.join(moduleDir, "ios", "Vendor", "GoatClientCoreFFI.xcframework"),
    iosStamp: path.join(moduleDir, "ios", "Vendor", "GoatClientCoreFFI.stamp.json"),
    jniLibs: path.join(moduleDir, "android", "src", "main", "jniLibs"),
    androidStamp: path.join(moduleDir, "android", "goat2_client_ffi.stamp.json"),
  };
}

function walkFiles(dir, out) {
  let entries;
  try {
    entries = fs.readdirSync(dir, { withFileTypes: true });
  } catch (error) {
    if (error && error.code === "ENOENT") return;
    throw error;
  }
  for (const entry of entries) {
    if (entry.name.startsWith(".")) continue;
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) walkFiles(full, out);
    else if (entry.isFile()) out.push(full);
  }
}

/** The input files, repository-relative with "/" separators, sorted. */
function fingerprintInputs(repoRoot = REPO_ROOT) {
  const files = [];
  for (const crate of FINGERPRINT_CRATES) {
    for (const name of CRATE_TOP_FILES) {
      const file = path.join(repoRoot, crate, name);
      if (fs.existsSync(file)) files.push(file);
    }
    walkFiles(path.join(repoRoot, crate, "src"), files);
  }
  for (const name of FINGERPRINT_FILES) {
    const file = path.join(repoRoot, name);
    if (fs.existsSync(file)) files.push(file);
  }
  return files.map((file) => path.relative(repoRoot, file).split(path.sep).join("/")).sort();
}

/** sha256 over each input's path and content hash: any change to the library's sources changes it. */
function sourceFingerprint(repoRoot = REPO_ROOT) {
  const hash = crypto.createHash("sha256");
  for (const relative of fingerprintInputs(repoRoot)) {
    const content = fs.readFileSync(path.join(repoRoot, relative));
    hash.update(relative + "\0" + crypto.createHash("sha256").update(content).digest("hex") + "\0");
  }
  return hash.digest("hex");
}

function fileSha256(file) {
  return crypto.createHash("sha256").update(fs.readFileSync(file)).digest("hex");
}

/** Hashes of the platform's generated bindings; null for a file that does not exist. */
function bindingHashes(platform, moduleDir) {
  const generated = paths(moduleDir).generated;
  return Object.fromEntries(
    BINDINGS[platform].map((relative) => {
      const file = path.join(generated, ...relative.split("/"));
      return [relative, fs.existsSync(file) ? fileSha256(file) : null];
    }),
  );
}

function androidAbis(env = process.env) {
  const raw = (env.GOAT_PEN_RS_ANDROID_ABIS || "").trim();
  if (raw === "") return [...DEFAULT_ANDROID_ABIS];
  const abis = raw.split(",").map((abi) => abi.trim()).filter(Boolean);
  for (const abi of abis) {
    if (!DEFAULT_ANDROID_ABIS.includes(abi)) throw new Error("GOAT_PEN_RS_ANDROID_ABIS: unknown ABI " + JSON.stringify(abi));
  }
  return abis;
}

function readStamp(file) {
  try {
    const stamp = JSON.parse(fs.readFileSync(file, "utf8"));
    return stamp && typeof stamp === "object" && stamp.schema === STAMP_SCHEMA ? stamp : null;
  } catch {
    return null;
  }
}

/**
 * Whether the platform's artifacts are present and built from the current sources. The stamp also pins the bindings
 * the library was built with: a library and bindings from different sources fail UniFFI's checksum check at the first
 * Rust call, so they only count as ready together.
 */
function artifactState(platform, options = {}) {
  const moduleDir = options.moduleDir || MODULE_DIR;
  if (platform !== "ios" && platform !== "android") throw new Error("unknown platform " + JSON.stringify(platform));
  const fingerprint = options.fingerprint || sourceFingerprint(options.repoRoot || REPO_ROOT);
  const p = paths(moduleDir);
  const problems = [];
  const stampFile = platform === "ios" ? p.iosStamp : p.androidStamp;
  const stamp = readStamp(stampFile);
  const hashes = bindingHashes(platform, moduleDir);
  for (const [relative, hash] of Object.entries(hashes)) {
    if (hash === null) problems.push("missing generated/" + relative);
  }
  if (platform === "ios") {
    for (const slice of IOS_SLICES) {
      const framework = path.join(p.xcframework, slice, "GoatClientCoreFFI.framework");
      const binary = path.join(framework, "GoatClientCoreFFI");
      const header = path.join(framework, "Headers", "GoatClientCoreFFI.h");
      if (!fs.existsSync(binary)) problems.push("missing " + path.relative(moduleDir, binary));
      else if (!fs.existsSync(header) || fileSha256(header) !== hashes["GoatClientCoreFFI.h"]) {
        problems.push("stale: " + path.relative(moduleDir, header) + " differs from generated/GoatClientCoreFFI.h");
      }
    }
  } else {
    for (const abi of options.abis || androidAbis(options.env || process.env)) {
      const so = path.join(p.jniLibs, abi, "libgoat2_client_ffi.so");
      if (!fs.existsSync(so)) problems.push("missing " + path.relative(moduleDir, so));
    }
  }
  if (stamp === null) {
    problems.push("missing or unreadable " + path.relative(moduleDir, stampFile));
  } else {
    if (stamp.platform !== platform) problems.push("stamp is for " + String(stamp.platform));
    if (stamp.fingerprint !== fingerprint) problems.push("stale: built from other Rust sources than this checkout");
    const stamped = stamp.bindings && typeof stamp.bindings === "object" ? stamp.bindings : {};
    for (const [relative, hash] of Object.entries(hashes)) {
      if (hash !== null && stamped[relative] !== hash) {
        problems.push("stale: generated/" + relative + " is not the one the library was built with");
      }
    }
  }
  return { platform, ready: problems.length === 0, problems };
}

/** auto (default): link when ready, else leave the module out; required: fail when not ready; off: never link. */
function linkMode(env = process.env) {
  const link = (env.GOAT_MOBILE_LINK_PEN_RS || "").trim().toLowerCase();
  const strict = (env.GOAT_MOBILE_REQUIRE_PEN_RS || "").trim();
  if (strict !== "" && strict !== "0" && strict !== "1") {
    throw new Error("GOAT_MOBILE_REQUIRE_PEN_RS must be 1 or 0 (got " + JSON.stringify(strict) + ")");
  }
  if (link === "0") {
    if (strict === "1") throw new Error("GOAT_MOBILE_LINK_PEN_RS=0 and GOAT_MOBILE_REQUIRE_PEN_RS=1 contradict each other");
    return "off";
  }
  if (link === "1" || strict === "1") return "required";
  if (link === "" || link === "auto") return "auto";
  throw new Error("GOAT_MOBILE_LINK_PEN_RS must be auto, 1 or 0 (got " + JSON.stringify(link) + ")");
}

function buildCommand(platform) {
  return "apps/mobile/modules/goat-pen-rs/scripts/build-goat-pen-rs.sh " + platform;
}

/**
 * The link decision for one platform. Throws in required mode when the artifacts are not ready; in auto mode a build
 * without them leaves goat-pen-rs out (the app then runs exactly as before it was linked) and says why.
 */
function decideLink(platform, options = {}) {
  const env = options.env || process.env;
  const mode = linkMode(env);
  if (mode === "off") {
    return { platform, mode, link: false, problems: [], message: MODULE_NAME + " left out (GOAT_MOBILE_LINK_PEN_RS=0)." };
  }
  const state = options.state || artifactState(platform, { ...options, env });
  if (state.ready) {
    return { platform, mode, link: true, problems: [], message: MODULE_NAME + " linked (" + platform + " artifacts match the sources)." };
  }
  const detail = state.problems.join("; ");
  if (mode === "required") {
    throw new Error(
      MODULE_NAME + " " + platform + " artifacts are not ready (" + detail + "). Build them with: " + buildCommand(platform) +
        " (or set GOAT_MOBILE_LINK_PEN_RS=0 to build without it).",
    );
  }
  return {
    platform,
    mode,
    link: false,
    problems: state.problems,
    message:
      MODULE_NAME + " left out of this " + platform + " build: " + detail + ". The app runs without the Rust client core " +
      "and conversation cache. Build them with: " + buildCommand(platform) + "; set GOAT_MOBILE_REQUIRE_PEN_RS=1 to fail instead.",
  };
}

function writeStamp(platform, options = {}) {
  const moduleDir = options.moduleDir || MODULE_DIR;
  const p = paths(moduleDir);
  const bindings = bindingHashes(platform, moduleDir);
  const missing = Object.keys(bindings).filter((relative) => bindings[relative] === null);
  if (missing.length > 0) throw new Error("cannot stamp: missing generated/" + missing.join(", generated/"));
  const stamp = {
    schema: STAMP_SCHEMA,
    platform,
    fingerprint: options.fingerprint || sourceFingerprint(options.repoRoot || REPO_ROOT),
    bindings,
    ...(platform === "android" ? { abis: options.abis || androidAbis(options.env || process.env) } : {}),
  };
  const file = platform === "ios" ? p.iosStamp : p.androidStamp;
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, JSON.stringify(stamp, null, 2) + "\n");
  return file;
}

module.exports = {
  DEFAULT_ANDROID_ABIS,
  FINGERPRINT_CRATES,
  MODULE_NAME,
  androidAbis,
  artifactState,
  buildCommand,
  decideLink,
  fingerprintInputs,
  linkMode,
  paths,
  sourceFingerprint,
  writeStamp,
};

function main(argv) {
  const [command, platform, ...rest] = argv;
  const platformArg = () => {
    if (platform !== "ios" && platform !== "android") throw new Error("platform must be ios or android");
    return platform;
  };
  switch (command) {
    case "fingerprint":
      process.stdout.write(sourceFingerprint() + "\n");
      return 0;
    case "mode":
      try {
        process.stdout.write(linkMode() + "\n");
        return 0;
      } catch (error) {
        process.stderr.write((error instanceof Error ? error.message : String(error)) + "\n");
        return 2;
      }
    case "write-stamp": {
      const abis = rest.length > 0 ? rest : undefined;
      process.stdout.write(writeStamp(platformArg(), { abis }) + "\n");
      return 0;
    }
    case "status": {
      const state = artifactState(platformArg());
      process.stdout.write(JSON.stringify(state) + "\n");
      return state.ready ? 0 : 1;
    }
    case "decide": {
      try {
        process.stdout.write(JSON.stringify(decideLink(platformArg())) + "\n");
        return 0;
      } catch (error) {
        process.stderr.write((error instanceof Error ? error.message : String(error)) + "\n");
        return 2;
      }
    }
    default:
      process.stderr.write("usage: link-state.cjs fingerprint | mode | write-stamp ios|android [abi...] | status ios|android | decide ios|android\n");
      return 64;
  }
}

if (require.main === module) process.exitCode = main(process.argv.slice(2));
