"use strict";

/**
 * Label taxonomy and deterministic rules shared by issue-triage.cjs and pr-labeler.cjs.
 *
 * Adapted from lidge-jun/opencodex .github/scripts/pr-labeler.cjs (type from the title prefix, commit fallback,
 * sticky human override). Pure data and pure functions: no network, no shell, and issue or PR text is only
 * matched against fixed regular expressions over a bounded slice.
 *
 * Existing goat-si/goat labels keep their names, colors and descriptions here; the workflows only create a
 * label that is missing and never edit or delete one. auto: false marks a label only a maintainer applies.
 */

const BOT_ACTORS = new Set(["github-actions[bot]"]);
const AREA_COLOR = "1d76db";
const OS_COLOR = "bfdadc";

const area = (name, description, extra = {}) => ({ name, group: "area", color: AREA_COLOR, description, ...extra });
const os = (name, platform) => ({ name, group: "os", color: OS_COLOR, description: "Specific to " + platform });

const LABELS = Object.freeze([
  { name: "bug", group: "type", color: "d73a4a", description: "Something isn't working" },
  { name: "enhancement", group: "type", color: "a2eeef", description: "New feature or request" },
  { name: "documentation", group: "type", color: "0075ca", description: "Improvements or additions to documentation" },
  { name: "chore", group: "type", color: "858567", description: "Maintenance, CI, tests, refactors, build or dependency changes; not a user-facing bug or feature" },
  { name: "ux", group: "type", color: "d4c5f9", description: "Usability or interaction problem in a feature that otherwise works" },
  { name: "duplicate", group: "maintainer", color: "cfd3d7", description: "This issue or pull request already exists", auto: false },
  { name: "invalid", group: "maintainer", color: "e4e669", description: "This doesn't seem right", auto: false },
  { name: "wontfix", group: "maintainer", color: "ffffff", description: "This will not be worked on", auto: false },
  { name: "needs-info", group: "maintainer", color: "c8ff00", description: "Waiting on the reporter for a concrete reproduction or spec", auto: false },
  { name: "roadmap", group: "maintainer", color: "886c00", description: "Accepted long-term work item; needs its own project cycle", auto: false },
  { name: "upstream-tracking", group: "maintainer", color: "720055", description: "Blocked on an upstream fix (provider CLI, OS, dependency); kept open for discoverability", auto: false },
  { name: "priority: P0", group: "priority", color: "b60205", description: "Critical: credential exposure, data loss, auth bypass, or a core path down with no workaround" },
  { name: "priority: P1", group: "priority", color: "d93f0b", description: "High: reproducible failure in a core path (threads, bots, host, Pen, pairing, computer use, release)" },
  { name: "priority: P2", group: "priority", color: "fbca04", description: "Medium: bug with a workaround, or a bounded enhancement" },
  { name: "priority: P3", group: "priority", color: "c5def5", description: "Low: polish, a large or experimental feature, an RFC or a roadmap item" },
  area("area:web", "Web client (also inside desktop)"),
  area("area:desktop", "Electron desktop shell"),
  area("area:mobile", "React Native iOS/Android app"),
  area("area:host", "GOAT 2 host: Rust host crates, store, engines wiring and host API"),
  area("area:server", "GOAT server: orchestration, WebSocket, persistence", { auto: false }),
  area("area:pen", "Pen relay and mesh"),
  area("area:goat-bot", "GOAT Bot, agent tools and orchestration MCP"),
  area("area:remote", "Remote hosts, SSH links and dispatch to other machines", { color: "1D76DB" }),
  area("area:providers", "Provider adapters, models and text generation", { color: "5319e7" }),
  area("area:cua", "Computer use: Cua driver, screen code and the screen.app() helper"),
  area("area:phone-use", "Phone Use: iOS/Android devices, simulators and emulators through screen.phone()"),
  area("area:fleet", "Fleet: machine pool, admission and multi-machine scheduling"),
  area("area:mcp", "MCP servers, catalog, dispatch and the ACP-MCP bridge"),
  area("area:memory", "GOAT memory"),
  area("area:release", "Release, signing, packaging, promotion and app distribution"),
  area("area:marketing", "Website, download page, store listings and public copy"),
  area("area:ci", "CI, build, dev tooling and scripts"),
  os("os:macos", "macOS"),
  os("os:linux", "Linux"),
  os("os:windows", "Windows"),
  os("os:ios", "iOS and iPadOS"),
  os("os:android", "Android"),
]);

const LABEL_BY_NAME = new Map(LABELS.map((label) => [label.name, label]));
const GROUP_OF = new Map(LABELS.map((label) => [label.name, label.group]));
const TYPE_LABELS = new Set(LABELS.filter((l) => l.group === "type").map((l) => l.name));
const PRIORITY_LABELS = new Set(LABELS.filter((l) => l.group === "priority").map((l) => l.name));

// Conventional-commit type -> type label (lidge-jun/opencodex PREFIX_TO_LABEL plus ux).
const PREFIX_TO_TYPE = Object.freeze({
  feat: "enhancement", feature: "enhancement", perf: "enhancement",
  fix: "bug", bugfix: "bug", hotfix: "bug",
  docs: "documentation", doc: "documentation",
  chore: "chore", refactor: "chore", style: "chore", test: "chore", tests: "chore", ci: "chore", build: "chore", revert: "chore",
  ux: "ux",
});

// First word of a sentence-style title, or the first word after a "scope:" prefix ("mobile: fix ...").
const VERB_TO_TYPE = Object.freeze({
  fix: "bug", fixes: "bug",
  add: "enhancement", adds: "enhancement", implement: "enhancement", introduce: "enhancement", support: "enhancement",
  document: "documentation", docs: "documentation",
  refactor: "chore", bump: "chore", chore: "chore",
});

// Issue title tags such as [Bug], [Feature request], [UX], [E2E-Android].
const TAG_TO_TYPE = Object.freeze({
  bug: "bug", e2e: "bug", regression: "bug", crash: "bug",
  feature: "enhancement", "feature request": "enhancement", feat: "enhancement", enhancement: "enhancement", rfc: "enhancement",
  ux: "ux", ui: "ux",
  docs: "documentation", doc: "documentation", documentation: "documentation",
  chore: "chore",
});

// Conventional scopes, issue tags and "scope:" prefixes -> area label.
const SCOPE_AREAS = Object.freeze({
  web: "area:web", desktop: "area:desktop", electron: "area:desktop", mobile: "area:mobile",
  host: "area:host", server: "area:host", pen: "area:pen", mesh: "area:pen", relay: "area:pen",
  bot: "area:goat-bot", bots: "area:goat-bot", "goat-bot": "area:goat-bot",
  remote: "area:remote", provider: "area:providers", providers: "area:providers", engine: "area:providers", engines: "area:providers",
  cua: "area:cua", "computer-use": "area:cua", phone: "area:phone-use", "phone-use": "area:phone-use",
  fleet: "area:fleet", mcp: "area:mcp", memory: "area:memory", release: "area:release",
  marketing: "area:marketing", site: "area:marketing", ci: "area:ci",
});

// Changed path -> area labels. The first matching rule wins for a path, so specific rules come first.
const AREA_PATH_RULES = Object.freeze([
  [/^\.github\/workflows\/(?:goat2-(?:release|promote|rollback|windows-release)|goat-nightly|web-app-deploy)\.yml$/, ["area:release"]],
  [/^scripts\/(?:release\/|goat2-release)/, ["area:release"]],
  [/^docs\/(?:RELEASE\.md$|operations\/(?:mobile-testflight|stable-promotion))/, ["area:release"]],
  [/^apps\/chrome-extension\/store-assets\//, ["area:marketing"]],
  [/^(?:\.github|scripts|tools)\//, ["area:ci"]],
  [/^apps\/mobile\/modules\/goat-pen[^/]*\//, ["area:mobile", "area:pen"]],
  [/^(?:apps\/mobile|crates\/goat2-(?:mobile-transport|client-ffi))\//, ["area:mobile"]],
  [/^apps\/desktop\//, ["area:desktop"]],
  [/^(?:apps\/(?:web|chrome-extension)|packages\/(?:provider-icons|motion|browser-core))\//, ["area:web"]],
  [/^(?:pen|packages\/pen-protocol|crates\/goat2-(?:pen-[^/]+|mesh|host-mesh|host-peer))\//, ["area:pen"]],
  [/^(?:packages\/agent-cursor|crates\/goat2-(?:host-cua|host-screen|screen-cell))\//, ["area:cua"]],
  [/^crates\/goat2-(?:phone|host-device)\//, ["area:phone-use"]],
  [/^crates\/goat2-fleet\//, ["area:fleet"]],
  [/^crates\/goat2-(?:host-mcp(?:-[^/]+)?|acp-mcp-bridge)\//, ["area:mcp"]],
  [/^crates\/goat2-(?:host-)?memory\//, ["area:memory"]],
  [/^(?:packages\/(?:bot-face|channels-bridge)|crates\/goat2-host-(?:bot|channels|slack))\//, ["area:goat-bot"]],
  [/^crates\/goat2-(?:engine-[^/]+|host-engines|host-media-gen)\//, ["area:providers"]],
  [/^(?:apps\/server|packages\/contracts-rs|crates\/goat2-(?:host[^/]*|thread-store|control|board|sandbox|secret-redaction|repo-map|contracts|parity))\//, ["area:host"]],
]);

// Lockfiles and manifests say nothing about the product area (a Dependabot bump touches every app).
const MANIFEST_PATH = /(?:^|\/)(?:package\.json|pnpm-lock\.yaml|pnpm-workspace\.yaml|Cargo\.lock|Cargo\.toml|go\.mod|go\.sum)$/;

// Issue and PR title words -> area label (run on stripQuoted(title)).
const AREA_TITLE_RULES = Object.freeze([
  [/\b(?:mobile|iphone|ipad|testflight|apk|phone app)\b/i, "area:mobile"],
  [/\b(?:desktop|electron|titlebar)\b/i, "area:desktop"],
  [/\b(?:web client|web app|composer|sidebar|chat renderer|browser workspace)\b/i, "area:web"],
  [/\b(?:host|goat2-host)\b/i, "area:host"],
  [/\b(?:pen|mesh|relay|raft)\b/i, "area:pen"],
  [/\b(?:bots?|goat bot)\b/i, "area:goat-bot"],
  [/\b(?:remote|ssh)\b/i, "area:remote"],
  [/\b(?:providers?|claude|codex|opencode|gemini|antigravity|copilot|cursor (?:agent|cli))\b/i, "area:providers"],
  [/\b(?:computer[- ]use|cua(?:-driver)?|screen\.app|accessibility tree|get_accessibility_tree)\b/i, "area:cua"],
  [/\b(?:phone[- ]use|screen\.phone|emulator|simulator)\b/i, "area:phone-use"],
  [/\b(?:fleet|machine pool)\b/i, "area:fleet"],
  [/\bmcp\b/i, "area:mcp"],
  [/(?<!out of )\b(?:memory|memories)\b(?!\s+(?:leaks?|usage|pressure|footprint|growth))/i, "area:memory"],
  [/\b(?:release (?:pipeline|build|workflow|notes|tag)|code ?sign(?:ing)?|notari[sz]\w*|installer|auto-?update|promotion|rollback)\b/i, "area:release"],
  [/\b(?:download page|landing page|website|trygoat\.ai|store listing)\b/i, "area:marketing"],
  [/\b(?:ci|github actions|flaky tests?|actionlint)\b/i, "area:ci"],
]);

const OS_PATH_RULES = Object.freeze([
  [/(?:^|[/_.-])(?:windows|win32|win64|winsw)(?:[/_.-]|$)|\.(?:ps1|psm1|nsi|nsh|bat|cmd)$/i, "os:windows"],
  [/(?:^|[/_.-])(?:macos|darwin|mac)(?:[/_.-]|$)/i, "os:macos"],
  [/(?:^|[/_.-])linux(?:[/_.-]|$)|\.service$/i, "os:linux"],
  [/(?:^|[/_.-])ios(?:[/_.-]|$)/i, "os:ios"],
  [/(?:^|[/_.-])android(?:[/_.-]|$)|^apps\/mobile\/.*\.kts?$/i, "os:android"],
]);

const OS_TITLE_RULES = Object.freeze([
  [/\b(?:windows|win1[01])\b/i, "os:windows"],
  [/\b(?:mac ?os|macbook|osx|darwin|mac)\b/i, "os:macos"],
  [/\b(?:linux|ubuntu|debian|fedora|wayland|x11)\b/i, "os:linux"],
  [/\b(?:ios|ipados|iphone|ipad|testflight)\b/i, "os:ios"],
  [/\b(?:android|apk)\b/i, "os:android"],
]);

const MAX_TITLE = 300;

/** Bounded, single-line copy of untrusted text; control characters become spaces. */
function cleanText(value, max = MAX_TITLE) {
  return String(value ?? "").slice(0, max).replace(/[\u0000-\u001f\u007f\u200b-\u200f\u202a-\u202e\u2066-\u2069]/g, " ");
}

/** Drop code spans and quoted text so a quoted error message or UI string does not pick labels. */
function stripQuoted(value) {
  return cleanText(value)
    .replace(/\x60[^\x60]*\x60/g, " ")
    .replace(/"[^"]*"/g, " ")
    .replace(/[\u201c][^\u201d]*[\u201d]/g, " ")
    .replace(/[\u2018][^\u2019]*[\u2019]/g, " ")
    .replace(/(^|[\s(\[])'[^']+'(?=$|[\s).,:;!?\]])/g, "$1 ");
}

function labelsOf(list) {
  return (Array.isArray(list) ? list : [])
    .map((label) => (typeof label === "string" ? label : label?.name))
    .filter((name) => typeof name === "string" && name.length > 0);
}

/**
 * Groups (type, priority, area, os) in which anyone but the Actions bot ever added or removed a taxonomy label.
 * The bot leaves such a group alone for good, like opencodex's sticky maintainer override.
 */
function humanTouchedGroups(events, botActors = BOT_ACTORS) {
  const groups = new Set();
  for (const event of Array.isArray(events) ? events : []) {
    if (event?.event !== "labeled" && event?.event !== "unlabeled") continue;
    const group = GROUP_OF.get(event.label?.name);
    const actor = event.actor?.login;
    // An event without an actor (deleted account, ghost) has unknown ownership: treat it as a person's.
    if (group && !(actor && botActors.has(actor))) groups.add(group);
  }
  return groups;
}

/** Labels whose latest "labeled" event came from the Actions bot: the only labels the bot may remove. */
function botOwnedLabels(events, botActors = BOT_ACTORS) {
  const latest = new Map();
  for (const event of Array.isArray(events) ? events : []) {
    if (event?.event === "labeled" && event.label?.name) latest.set(event.label.name, event.actor?.login);
  }
  return new Set([...latest].filter(([, actor]) => actor && botActors.has(actor)).map(([name]) => name));
}

function matchAll(rules, text) {
  const out = new Set();
  for (const [pattern, label] of rules) if (pattern.test(text)) out.add(label);
  return out;
}

/** Areas named by a conventional scope ("feat(host,web): ...") or a short "scope:" prefix ("Bot Home: ..."). */
function scopeAreas(title) {
  const text = cleanText(title);
  const conventional = text.match(/^[A-Za-z]+\(([^)]{1,80})\)!?\s*:/);
  const prefix = conventional ? null : text.match(/^([A-Za-z][\w .+/-]{0,40}?)\s*:/);
  const scope = conventional ? conventional[1] : prefix && prefix[1].trim().split(/\s+/).length <= 4 ? prefix[1] : "";
  const out = new Set();
  for (const token of scope.toLowerCase().split(/[\s,/+]+/)) {
    if (Object.prototype.hasOwnProperty.call(SCOPE_AREAS, token)) out.add(SCOPE_AREAS[token]);
  }
  return out;
}

function lookup(map, key) {
  const k = String(key || "").toLowerCase();
  return Object.prototype.hasOwnProperty.call(map, k) ? map[k] : null;
}

/** Type label from a title: conventional prefix, then "scope: verb", then a leading verb. */
function typeFromTitle(title) {
  const text = cleanText(title);
  const conventional = text.match(/^([a-zA-Z]+)(?:\([^)]*\))?!?\s*:/);
  if (conventional && lookup(PREFIX_TO_TYPE, conventional[1])) return lookup(PREFIX_TO_TYPE, conventional[1]);
  const scoped = text.match(/^[^:]{1,40}:\s*([A-Za-z]+)\b/);
  if (scoped && lookup(VERB_TO_TYPE, scoped[1])) return lookup(VERB_TO_TYPE, scoped[1]);
  const sentence = text.match(/^([A-Za-z]+)\s+\S/);
  if (sentence) return lookup(PREFIX_TO_TYPE, sentence[1]) || lookup(VERB_TO_TYPE, sentence[1]);
  return null;
}

module.exports = {
  BOT_ACTORS,
  LABELS,
  LABEL_BY_NAME,
  GROUP_OF,
  TYPE_LABELS,
  PRIORITY_LABELS,
  PREFIX_TO_TYPE,
  VERB_TO_TYPE,
  TAG_TO_TYPE,
  SCOPE_AREAS,
  AREA_PATH_RULES,
  AREA_TITLE_RULES,
  MANIFEST_PATH,
  OS_PATH_RULES,
  OS_TITLE_RULES,
  cleanText,
  stripQuoted,
  labelsOf,
  humanTouchedGroups,
  botOwnedLabels,
  matchAll,
  scopeAreas,
  lookup,
  typeFromTitle,
};
