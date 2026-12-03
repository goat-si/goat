#!/usr/bin/env node
// Differential golden for the P3-U desktop ports: runs GOAT v1's own TypeScript
// (apps/server/src/screenCode/{DesktopTreeText,DesktopObservationBudget,DesktopFrames}.ts @ 916b5ccc1b2)
// over a fixed corpus and writes golden.json, which the Rust tests in
// crates/goat2-host-cua/src/cua/desktop/golden_tests.rs replay. Never edit golden.json by hand.
// Usage: node --experimental-strip-types gen-golden.mjs <v1 checkout> [out]
import { execFileSync } from "node:child_process";
import NodeCryptoModule from "node:crypto";
import { syncBuiltinESMExports } from "node:module";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join, dirname } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const V1_COMMIT = "916b5ccc1b2";
const v1 = process.argv[2] ?? join(homedir(), "Developer/goat");
const out = process.argv[3] ?? join(dirname(fileURLToPath(import.meta.url)), "golden.json");
const scratch = join(homedir(), ".cache/goat2/scratch/computer_use/v1diff");
rmSync(scratch, { recursive: true, force: true });
mkdirSync(scratch, { recursive: true });
const load = async (name) => {
  const src = execFileSync("git", ["-C", v1, "show", V1_COMMIT + ":apps/server/src/screenCode/" + name + ".ts"], {
    encoding: "utf8",
  });
  const file = join(scratch, name + ".ts");
  writeFileSync(file, src);
  return import(pathToFileURL(file).href);
};
const T = await load("DesktopTreeText");
const B = await load("DesktopObservationBudget");
const F = await load("DesktopFrames");
const D = await load("DesktopObserveDepth");

const plain = (v) =>
  v instanceof Map ? [...v.entries()].map(([k, x]) => [k, plain(x)])
  : v instanceof Set ? [...v]
  : Array.isArray(v) ? v.map(plain)
  : v && typeof v === "object" ? Object.fromEntries(Object.entries(v).map(([k, x]) => [k, plain(x)]))
  : v === undefined ? null
  : v;

// ---- corpus ----
const trees = [
  "",
  "- [0] AXWindow \"Untitled\"\n  - [1] AXToolbar\n    - [2] AXButton \"Bold\" [id=bold actions=[AXPress]]\n  - [3] AXScrollArea\n    - [4] AXTextArea = \"hello\"",
  "- [0] AXWindow \"Activity Monitor\"\n  - [1] AXTable\n    - [2] AXColumn \"Process Name\"\n      - [3] AXButton \"Process Name\" [actions=[AXPress]]\n    - [4] AXRow\n      - [5] AXCell\n        - AXStaticText \"WindowServer\"\n      - [6] AXCell\n        - AXStaticText = \"72.9\"\n    - [7] AXRow\n      - [8] AXCell\n        - AXStaticText \"kernel_task\"\n      - [9] AXCell\n        - AXStaticText = \"12.0\"\n  - [10] AXButton \"Stop\" (Quit process)",
  "- [0] AXWindow \"About\"\n  - AXGroup\n    - AXStaticText \"Chip\"\n    - AXStaticText \"Apple M5 Max\"\n  - AXGroup\n    - AXStaticText \"Memory\"\n    - AXStaticText = \"128 GB\"\n  - AXGroup\n    - AXStaticText \"Sentence.\"\n    - AXStaticText \"x\"",
  "- [9] AXRow\n  - AXStaticText \"first\"\n- [2] AXRow\n  - AXStaticText \"second\"\n- [9] AXCell\n  - AXStaticText \"dup\"",
  "- [0] AXWindow \"CRLF\"\r\n  - [1] AXButton \"OK\"\r\n  - [2] AXButton \"Cancel\"",
  "- [0] AXWindow \"Ünïcødé 한글 😀\"\n  - [1] AXRow\n    - AXStaticText \"  안녕하세요 😀 \"\n  - [2] AXCell\n    - AXStaticText \"\\u00e9t\\u00e9 \\\"q\\\"\"\n  - [3] AXTextField \"name\" = \"value\" (help)",
  "- [0] AXWindow \"Odd\"\n  - [1] AXButton \"unpaired\n  continued\" [id=x]\n  - [2] AXStaticText \"a\" = \"b\"\n  not a tree line\n  - [12345678901234567890] AXButton \"huge\"\n  - [9007199254740993] AXButton \"rounded\"",
  "\t- [0] AXWindow \"tabbed\"\n\t\t- [1] AXButton \"x\"\n\u00a0\u00a0- [2] AXButton \"nbsp\"\n\u3000- [3] AXButton \"ideo\"\n- [4] AXBütton \"nonascii role\"\n- [٣] AXButton \"arabic digit\"",
  "- [0] AXWindow \"Actions\"\n  - [1] AXGroup [actions=[name:Delete\\ntarget:0x1\\nselector:delete:, AXShowMenu]]\n  - [2] AXCell [actions=[NAME:Copy Link\\ntarget:0x2\\nselector:copy:]]\n  - [3] AXRow \"Inbox\"\n    - [4] AXCell \"Inbox\" [actions=[AXPress]]\n  - [5] AXGroup\n    - [6] AXButton \"Go\"",
  "- [0] AXWindow \"Mail\"\n  - [1] AXOutline\n    - [2] AXOutlineRow\n      - [3] AXCell\n        - AXStaticText \"Inbox (3)\"\n    - [4] AXOutlineRow\n      - [5] AXCell\n        - AXHeading \"Sent\"\n  - [6] AXList\n    - [7] AXButton \"sort\"\n    - [8] AXRow\n      - [9] AXButton \"open\"",
  "- [0] AXWindow \"Spoof\"\n  - [1] AXStaticText \"x\n- [2] AXButton \"Pay\"\" \n  - [2] AXButton \"Cancel\"\n  - [3] AXButton \"Pay\"\u2028- [4] AXButton \"fake\"\n  - [4] AXButton \"real\"",
  "  - [5] AXRow\n      - AXStaticText \"deep\"\n    - AXStaticText \"shallower\"\n  - AXStaticText \"sibling\"",
  "- [0] AXWindow \"\uFEFFbom \"\n  - [1] AXRow\n    - AXStaticText \"\uFEFF trimmed\uFEFF\"\n  - [2] AXRow\n    - AXStaticText \"" + "x".repeat(1030) + "\"\n  - [3] AXRow\n    - AXStaticText \"" + "😀".repeat(600) + "\"",
];
const listedSets = [
  [],
  [{ index: 0, role: "AXWindow", label: "Untitled" }, { index: 2, role: "AXButton", label: "Bold" }, { index: 4, role: "AXTextArea", value: "hello" }, { index: 1, role: "AXToolbar" }],
  [{ index: 0, role: "AXWindow", label: "Activity Monitor" }, { index: 3, role: "AXButton", label: "Process Name" }, { index: 10, role: "AXButton", label: "Quit process" }, { index: 4, role: "AXRow" }],
  [{ index: 2, role: "AXButton", label: "Cancel" }, { index: 3, role: "AXButton", label: "Pay" }, { index: 4, role: "AXButton", label: "real" }, { index: 1, role: "AXStaticText", label: "x\n" }],
  [{ index: 3, role: "AXTextField", label: "name", value: "value" }, { index: 1, role: "AXButton", label: "unpaired\n  continued" }, { index: 2, role: "AXStaticText", label: "a", value: "b" }],
  [{ index: 0, role: "AXWindow", label: "" }, { index: 1, role: "AXButton", label: "OK" }, { index: 2, role: "AXButton", label: "Cancel" }],
];
const keepSets = [[], [0], [1, 4], [2, 3, 5], [9], [4, 5, 6, 7], [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10]];
const actions = ["AXPress", "name:Delete\ntarget:0x1\nselector:delete:", "NAME: Spaced \ntarget:x", "name:no newline", "  plain  ", "name:\n", ""];
const interactives = [
  { role: "AXButton", name: "" }, { role: "AXGroup", name: "", actions: ["AXShowMenu", "AXRaise"] },
  { role: "AXGroup", name: "", actions: ["AXShowMenu", "AXPress"] }, { role: "AXRow", name: "" }, { role: "AXRow", name: "x" },
  { role: "AXCell", name: "y" }, { role: "AXOutlineRow", name: "z" }, { role: "AXSecureTextField", name: "" }, { role: "AXStaticText", name: "t" },
];

const cases = [];
const record = (fn, args, run) => cases.push({ fn, args: plain(args), out: plain(run()) });
for (const tree of trees) {
  record("parseTree", [tree], () => T.parseTree(tree));
  record("namesFromTree", [tree], () => T.namesFromTree(T.parseTree(tree)));
  record("repeatedIndexes", [tree], () => T.repeatedIndexes(T.parseTree(tree)));
  record("pairTreeText", [tree], () => T.pairTreeText(tree));
  record("cleanActionText", [tree], () => T.cleanActionText(tree));
  for (const listed of listedSets) {
    record("unmarkUnverified", [tree, listed], () => T.unmarkUnverified(tree, listed));
    record("titledIndexes", [tree, listed], () => T.titledIndexes(tree, listed));
    record("spansLines", [tree, listed], () => T.spansLines(tree, listed));
  }
  for (const keep of keepSets) record("keepTreeLines", [tree, keep], () => T.keepTreeLines(tree, new Set(keep)));
}
for (const a of actions) record("actionName", [a], () => T.actionName(a));
for (const e of interactives) record("isInteractive", [e], () => T.isInteractive(e));

// Budget: elements derived from each tree's numbered lines, with names and frames from a fixed rule.
const viewport = { x: 0, y: 0, width: 100, height: 100 };
for (const tree of trees) {
  const lines = T.parseTree(tree).filter((l) => l.index !== undefined && Number.isSafeInteger(l.index));
  const seen = new Set();
  const elements = lines.filter((l) => !seen.has(l.index) && seen.add(l.index)).map((l, at) => ({
    index: l.index, role: l.role, name: l.words ?? "",
    ...(l.role === "AXButton" || l.role === "AXCell" ? { actions: at % 2 ? ["AXPress"] : ["AXShowMenu"] } : {}),
    ...(at % 3 === 2 ? {} : { frame: { x: at * 40, y: at * 15, width: 30, height: 10 } }),
  }));
  for (const vp of [undefined, viewport]) {
    record("desktopCutOrder", [elements, tree, vp ?? null, null], () => B.desktopCutOrder(elements, tree, vp));
    const frames = new Map(elements.map((e, at) => [e.index, { x: 200 - at * 50, y: 0, width: 20, height: 20 }]));
    record("desktopCutOrder", [elements, tree, vp ?? null, [...frames.entries()]], () => B.desktopCutOrder(elements, tree, vp, frames));
  }
  const cut = B.desktopCutOrder(elements, tree, viewport);
  const words = Object.fromEntries(elements.map((e) => [e.index, e.index % 4 === 0 ? "  " : "w" + e.index + " " + e.name]));
  for (let n = 0; n <= cut.order.length; n += Math.max(1, Math.floor(cut.order.length / 3))) {
    const dropped = cut.order.slice(0, n);
    record("cutTreeText", [tree, dropped, [...cut.compactRows], words], () =>
      B.cutTreeText(tree, new Set(dropped), cut.compactRows, (i) => words[i] ?? ""));
  }
  const long = { 5: "x".repeat(300), 8: "😀".repeat(150) };
  record("cutTreeText", [tree, cut.order, [...cut.compactRows], long], () =>
    B.cutTreeText(tree, new Set(cut.order), cut.compactRows, (i) => long[i] ?? ""));
}
const dropLists = [[], [3], [1, 2, 3, 7, 9, 10, 11], [5, 1, 3, 2], Array.from({ length: 120 }, (_, i) => i * 2), Array.from({ length: 400 }, (_, i) => i * 3 + 1000000)];
for (const d of dropLists) for (const next of [undefined, 0, 42]) record("cutDetail", [d, next ?? null], () => B.cutDetail(d, next));

// Frames.
const frame = (x, y, w, h) => ({ x, y, w, h });
const entrySets = [
  [],
  [{ role: "AXWindow", element_index: 0, frame: frame(0, 0, 100, 100) }, { element_index: 1, parent_index: 0, element_token: "a", frame: frame(10, 10, 20, 20) }],
  [{ role: "window", element_index: 0, frame: frame(0, 0, 100, 100) }, { role: "dialog", element_index: 5, frame: frame(50, 50, 10, 10) }],
  [{ role: "AXWindow", element_index: 0, frame: frame(0, 0, 0, 100) }, { element_index: 1, parent_index: 0, element_token: "zero", frame: frame(0, 0, 1, 1) }],
  [{ role: "AXGroup", element_index: 0, frame: frame(0, 0, 100, 100) }, { element_index: 1, parent_index: 0, element_token: "g", frame: frame(1, 1, 1, 1) }, { element_index: 2, element_token: "", frame: frame(0, 0, 1, 1) }],
  [{ role: "File Chooser", element_index: 0, frame: frame(0, 0, 50, 50) }, { element_index: 1, parent_index: 0, element_token: "fc", frame: { x: 1, y: "2", w: 3, h: 4 } }, { element_index: 1.5, element_token: "frac", frame: frame(1, 1, 1, 1) }, { element_index: -1, element_token: "neg", parent_index: 0, frame: frame(1, 1, 1, 1) }],
  [{ role: "AXWindow", element_index: 0, frame: frame(0, 0, 10, 10) }, { role: "AXWindow", element_index: 1, frame: frame(0, 0, 10, 10) }],
];
for (const e of entrySets) {
  record("elementFrames", [e], () => F.elementFrames(e));
  record("windowOrigin", [e], () => F.windowOrigin(e));
}
const rects = [frame(0, 0, 10, 10), frame(0, 0, 0, 10), frame(-5, -5, 10, 10), frame(20, 0, 10, 10)];
for (const p of [undefined, { frame: rects[0] }, { frame: rects[3], window: rects[0] }, { frame: rects[0], window: rects[1] }, { frame: frame(0, 0, 20, 20), window: rects[2] }])
  for (const b of [undefined, ...rects]) record("aimOf", [p ?? null, b ?? null], () => F.aimOf(p, b));
for (const v of [null, {}, { x: 0, y: 0, width: 10, height: 10 }, { x: 0, y: 0, width: 10 }, { x: 0, y: 0, width: 1e309, height: 1 }, { x: "1", y: 0, width: 1, height: 1 }, [1, 2]])
  record("boundsOf", [v], () => F.boundsOf(v));
for (const [a, b] of [[rects[0], rects[0]], [rects[0], rects[1]], [frame(-0, 0, 1, 1), frame(0, 0, 1, 1)]]) record("sameRect", [a, b], () => F.sameRect(a, b));

// Observe depth: the same trees plus driver partial-walk notes and blank lines.
const depthTrees = [
  ...trees,
  "- [0] AXWindow \"W\"\n  - [1] AXGroup\n    - [2] AXButton \"a\"\n\nPARTIAL TREE: walk cut at 500 nodes\n\n",
  "- [0] AXWindow \"W\"\n  - [1] AXStaticText \"PARTIAL TREE in text\"\n  - [2] AXButton \"b\"",
  "- [0] AXWindow \"W\"\nPARTIAL TREE\n  - [1] AXButton \"after note\"",
  "- [0] AXWindow \"W\"\n  - AXGroup\n    - [1] AXButton \"x\"\n    - [2] AXButton \"y\"\n      - [3] AXImage\n  - [4] AXGroup\n    - AXStaticText \"t\"\n      - [5] AXButton \"deep\"\n\n   \n  - [6] AXButton \"z\"",
];
for (const tree of depthTrees) {
  record("stripPartialNote", [tree], () => D.stripPartialNote(tree));
  for (const listed of [[], listedSets[3], listedSets[4]])
    record("structureProblem", [tree, listed], () => D.structureProblem(tree, listed));
  for (const depth of [0, 1, 2, 5]) record("treeToDepth", [tree, depth], () => D.treeToDepth(tree, depth));
  for (const index of [0, 1, 2, 4, 5, 9]) record("treeWithin", [tree, index], () => D.treeWithin(tree, index));
  record("numbersIn", [tree], () => D.numbersIn(tree));
  const counts = D.treeToDepth(tree, 1).counts;
  for (const orMore of [false, true])
    record("withChildCounts", [tree, [...counts.entries()], orMore], () => D.withChildCounts(tree, counts, orMore));
}

// Screen observations (app half): render sequences on a fresh index with 36-character counter ids.
// Drafts are stored once (golden.drafts); a case names a draft and a tree budget, and the steps
// below are rebuilt the same way by golden_tests.rs.
let idCounter = 0;
NodeCryptoModule.randomUUID = () => "00000000-0000-4000-8000-" + String(++idCounter).padStart(12, "0");
syncBuiltinESMExports();
await load("TabObservationDiff");
const O = await load("ScreenObservations");
const appDraft = (tree, n) => {
  const open = [];
  const seenIdx = new Set();
  const elements = [];
  for (const line of T.parseTree(tree)) {
    while (open.length > 0 && open.at(-1).depth >= line.depth) open.pop();
    const parent = [...open].reverse().find((l) => l.index !== undefined)?.index;
    open.push(line);
    if (line.index === undefined || !Number.isSafeInteger(line.index) || seenIdx.has(line.index)) continue;
    seenIdx.add(line.index);
    const at = elements.length;
    elements.push({
      role: line.role,
      name: line.words ?? "",
      driverToken: "tok-" + line.index,
      index: line.index,
      ...(at % 2 ? { actions: ["AXPress", "AXShowMenu", "a".repeat(100)] } : {}),
      ...(at % 3 === 0 ? { frame: { x: at * 40, y: at * 15, width: 30, height: 10.5 } } : {}),
      ...(at % 4 === 1 ? { enabled: false, focused: true } : {}),
      ...(at % 5 === 2 ? { text: "t😀".repeat(1400), selectedText: "s", selectedTextRange: { location: 1, length: 2 } } : {}),
      ...(at % 6 === 3 ? { valueDescription: "v", url: "https://x", id: "ax-" + at } : {}),
      ...(at === 4 ? { role: "textbox" } : {}),
      ...(parent === undefined ? {} : { parent }),
    });
  }
  return {
    targetRef: { kind: "app", id: "target-1", generation: 1 },
    targetGeneration: 1,
    surfaceGeneration: 1,
    indexedText: tree,
    complete: n % 3 !== 2,
    truncated: n % 5 === 4,
    loading: false,
    title: "Title " + n,
    ...(n % 2 ? { url: "https://example.com/" + "u".repeat(50) } : {}),
    lineage: "L",
    ...(n % 4 === 1 ? { omitted: [{ kind: "frames" }] } : {}),
    ...(n % 4 === 3 ? { omitted: [{ kind: "budget", detail: "x" }] } : {}),
    viewport: { x: 0, y: 0, width: 100, height: 100 },
    ...(n % 2 ? { screenFrames: elements.map((e, at) => [e.index, { x: 200 - at * 50, y: 0, width: 20, height: 20 }]) } : {}),
    elements,
  };
};
const drafts = trees.map(appDraft);
const firstId = "00000000-0000-4000-8000-000000000001";
// Keep in step with golden_tests.rs steps().
const steps = (draft, treeBytes) => [
  { draft, mode: "full", limits: { treeBytes } },
  { draft: { ...draft, elements: draft.elements.slice(-2) }, mode: "query", scope: "after [3]", page: firstId, limits: { treeBytes } },
  { draft: { ...draft, indexedText: "~ [1] AXButton changed\n+ [2] AXButton new" }, mode: "diff", prediffed: true, baseObservationId: firstId, limits: { treeBytes } },
  { draft, mode: "query", page: firstId, limits: { treeBytes } },
  { draft, mode: "diff", baseObservationId: "00000000-0000-4000-8000-000000000002", scope: "window", limits: { treeBytes } },
  { draft, mode: "diff", resetReason: "asked", scope: "other", limits: { treeBytes } },
];
const v1Input = (step) => ({
  ...step,
  draft: { ...step.draft, ...(step.draft.screenFrames ? { screenFrames: new Map(step.draft.screenFrames) } : {}) },
});
drafts.forEach((draft, n) => {
  for (const treeBytes of [65536, 4000, 2000, 1200, 600, 300]) {
    record("renderSequence", [n, treeBytes], () => {
      idCounter = 0;
      const observations = new O.ScreenObservations();
      const outs = [];
      for (const step of steps(draft, treeBytes)) {
        try {
          outs.push(observations.renderObservation(v1Input(step)));
        } catch (error) {
          outs.push({ error: String(error.message) });
        }
      }
      const first = outs[0]?.elements ?? [];
      return {
        outs,
        resolved: first.map((e) => observations.index.resolveElement(e.ref) ?? null),
        editable: first.map((e) => observations.index.isEditable(e.ref)),
      };
    });
  }
});

// Observe read. DesktopObserveRead imports only fail() from DesktopDriverReplies, whose other
// imports need packages; the generator gives it v1's own fail() text, cut from that file.
{
  const replies = execFileSync("git", ["-C", v1, "show", V1_COMMIT + ":apps/server/src/screenCode/DesktopDriverReplies.ts"], { encoding: "utf8" });
  const failText = replies.match(/export const fail = \([\s\S]*?\n\}\);\n/)[0];
  writeFileSync(join(scratch, "DesktopDriverReplies.ts"), failText);
}
await load("ScreenObservations");
const R = await load("DesktopObserveRead");
const entriesOf = (tree, n) => {
  const open = [];
  const out = [];
  T.parseTree(tree).forEach((line, at) => {
    while (open.length > 0 && open.at(-1).depth >= line.depth) open.pop();
    const parent = [...open].reverse().find((l) => l.index !== undefined)?.index;
    open.push(line);
    const k = at + n;
    out.push({
      ...(line.index === undefined || k % 7 === 6 ? {} : { element_index: line.index }),
      ...(k % 9 === 8 ? {} : { element_token: "tok-" + at }),
      role: line.role,
      ...(line.words !== undefined && k % 3 !== 1 ? { label: line.words } : {}),
      ...(k % 4 === 2 ? { value: k % 8 === 2 ? "" : "val " + at } : {}),
      ...(k % 2 ? { actions: ["AXPress", "name:Open\ntarget:0x1\nselector:open:", 5] } : {}),
      ...(k % 5 === 1 ? { enabled: false, selected: true, focused: "yes" } : {}),
      frame: k % 6 === 5 ? { x: 1, y: "2", w: 3, h: 4 } : { x: 10 + at * 5, y: 20 + at * 3, w: 30, h: 10.5 },
      ...(parent === undefined ? {} : { parent_index: parent }),
      ...(k % 5 === 3 ? { selected_text: k % 15 === 3 ? "sel😀".repeat(1100) : "sel😀", selected_text_range: { location: 2, length: 3, ...(k % 10 === 3 ? { units: "bytes" } : {}) } } : {}),
      ...(k % 6 === 4 ? { value_description: "desc", url: "https://u", identifier: "id-" + at, min: 0, max: 10.5 } : {}),
      depth: line.depth,
    });
  });
  return out;
};
const queries = [undefined, null, {}, { role: "  " }, { role: "button" }, { role: "AXRow" }, { name: "PRO" }, { text: "val" }, { id: "id-4" }, { name: " x ", text: "y", id: "z", role: "cell" }];
const entryTable = trees.map(entriesOf);
trees.forEach((tree, n) => {
  const entries = entryTable[n];
  record("desktopRows", [n], () => R.desktopRows(entries, tree));
  const rows = R.desktopRows(entries, tree);
  const frames = F.elementFrames(entries);
  const origin = F.windowOrigin(entries);
  record("placeInWindow", [n], () => R.placeInWindow(rows, entries, frames, origin));
  for (const bounds of [undefined, { x: 0, y: 0, w: 100, h: 50 }])
    record("screenPlacement", [n, bounds ?? null], () => {
      const p = R.screenPlacement(rows, bounds);
      return { ...p, screenFrames: [...p.screenFrames.entries()].sort((a, b) => a[0] - b[0]) };
    });
  for (const query of queries) {
    const q = R.desktopQuery(query);
    record("desktopQuery", [query ?? null], () => q ?? null);
    if (q) record("matchesQuery", [n, q], () => rows.map((row) => R.matchesQuery(row, q)));
  }
  for (const filtered of [false, true]) {
    const state = { tree_markdown: tree, elements_complete: n % 2 === 0, truncated: n % 3 === 0, ...(n % 4 === 0 ? { truncation_reason: "max_nodes reached while walking a very long window" } : {}), window_title: n % 5 ? "Window " + n : "", title: "T" };
    record("treeOf", [n, state, filtered], () => R.treeOf(state, entries, filtered));
    for (const [matched, covered] of [[0, 0], [0, 37], [2, 5]])
      record("queryOmission", [state, matched, filtered, covered, R.desktopQuery(queries[9]) ?? null], () => R.queryOmission(state, matched, filtered, covered, R.desktopQuery(queries[9])));
    for (const limit of [4096, 256])
      record("buildObservedDraft", [n, state, filtered, limit], () => {
        const d = R.buildObservedDraft({
          targetRef: { kind: "app", id: "t", generation: 3 }, generation: 3, state, filtered, limit, shown: rows,
          shownText: "shown " + n, omitted: R.framesOmission(n % 3), screen: R.screenPlacement(rows, { x: 0, y: 0, w: 9, h: 9 }),
          fallbackTitle: n % 2 ? "fallback" : undefined,
        });
        return { ...d, screenFrames: [...d.screenFrames.entries()].sort((a, b) => a[0] - b[0]) };
      });
  }
  record("shownTree", [n, false], () => R.shownTree(tree));
  record("shownTree", [n, true], () => R.shownTree(tree, entries));
  record("listedOf", [n], () => R.listedOf(entries));
});
for (const n of [0, 1, 7]) record("framesOmission", [n], () => R.framesOmission(n));
for (const n of [256, 1024]) record("boundedReadDetail", [n], () => R.boundedReadDetail(n));
for (const a of [false, true]) for (const b of [false, true]) record("tooLargeStep", [a, b], () => R.tooLargeStep(a, b));
for (const sheet of [false, true]) for (const query of [false, true]) for (const interactive of [false, true])
  record("observeScope", [sheet, 7, 3, query, interactive], () => R.observeScope(sheet, 7, 3, query, interactive) ?? null);

// Tree state and window intent.
const S = await load("DesktopTreeState");
const W = await load("DesktopWindowIntent");
trees.forEach((tree, n) => {
  const base = entryTable[n];
  const varied = base.map((e, i) => (i % 4 === 0 ? { ...e, description: e.label } : i % 4 === 1 ? { ...e, title: "other" } : i % 4 === 2 ? { ...e, title: e.label } : e));
  const diff = tree.split("\n").map((l, i) => (i % 2 ? l.replace(/^\s*- \[/, "~ [") : l)).join("\n");
  const states = [
    { elements: base, tree_markdown: tree },
    { elements: varied, tree_markdown: tree },
    { elements: varied, tree_markdown: tree, tree_diff: diff },
    { elements: [...base, "junk", null], tree_markdown: tree, label: "x" },
  ];
  states.forEach((state, v) => {
    for (const filtered of [false, true])
      for (const [q, interactive] of [[undefined, false], [undefined, true], [queries[4], false], [queries[7], false]]) {
        const query = R.desktopQuery(q);
        // Projected to keep the golden small: rows in full only for the plain read.
        record("parseDesktopTreeState", [n, v, filtered, query ?? null, interactive], () => {
          const t = S.parseDesktopTreeState({ state, filtered, query, interactive });
          return { elements: t.elements.length, markdown: t.markdown, ...(query === undefined && !interactive ? { rows: t.rows } : {}), shown: t.shown.map((r) => r.driverToken), shownText: t.shownText };
        });
      }
  });
  record("fastShownTree", [tree, n, false], () => S.fastShownTree(tree, base, false));
  record("fastShownTree", [tree, n, true], () => S.fastShownTree(tree, undefined, true));
  record("canLiftNamesFromTree", [n], () => S.canLiftNamesFromTree(base, tree));
});
const intents = [
  ["press_key", { key: "cmd+w" }], ["press_key", { key: "W", modifiers: ["Command"] }], ["press_key", { key: "n", modifiers: ["meta"] }],
  ["press_key", { key: "cmd++" }], ["press_key", { key: "+" , modifiers: ["cmd"] }], ["press_key", { key: "q" }], ["press_key", { key: "CTRL+Q" }],
  ["press_key", { key: ",", modifiers: ["cmd", 3] }], ["press_key", { key: 5, modifiers: "cmd" }],
  ["invoke_menu", { path: ["File", "New Window"] }], ["invoke_menu", { path: ["File", "  Close All "] }], ["invoke_menu", { path: ["파일", "새로운 탭"] }],
  ["invoke_menu", { path: ["파일", "닫기"] }], ["invoke_menu", { path: ["Edit", "Copy"] }], ["invoke_menu", { path: [] }], ["invoke_menu", { path: ["QUIT"] }],
  ["click", {}, "Close button"], ["click", {}, " 닫기 버튼 "], ["click", {}, "close"], ["click", {}], ["scroll", {}, "close button"],
];
for (const [tool, forwarded, name] of intents)
  record("windowIntentOf", [tool, forwarded, name ?? null], () => W.windowIntentOf(tool, forwarded, name === undefined ? undefined : { role: "AXButton", name, driverToken: "t" }) ?? null);
for (const [tool, value] of [["click", { hit: { name: "Close Button" } }], ["click", { hit: { name: "x" } }], ["click", { hit: "close button" }], ["press_key", { hit: { name: "close button" } }], ["click", null]])
  record("hitCloseButton", [tool, value], () => W.hitCloseButton(tool, value));

// Target points. The v1 file reads the host platform from a package; every case names it, so the
// generator swaps that import line for a constant.
{
  const src = execFileSync("git", ["-C", v1, "show", V1_COMMIT + ":apps/server/src/screenCode/DesktopTargetPoints.ts"], { encoding: "utf8" });
  const swapped = src.replace('import * as HostProcess from "@goat/shared/HostProcess";', 'const HostProcess = { Platform: { defaultValue: () => "darwin" } };');
  if (swapped === src) throw new Error("HostProcess import not found");
  writeFileSync(join(scratch, "DesktopTargetPoints.ts"), swapped);
}
const P = await import(pathToFileURL(join(scratch, "DesktopTargetPoints.ts")).href);
const shot = (id, w, h, extra = {}) => ({ regionId: id, basis: { x: 100, y: 50, w, h }, pixelWidth: w * 2, pixelHeight: h * 2, scale: 2, ...extra });
const pointStates = [
  { platform: "darwin", frames: 1, framesBasis: { x: 0, y: 0, w: 100, h: 100 }, windowBounds: { x: 5, y: 5, w: 80, h: 60 }, screenshots: [shot("r1", 80, 60), shot("r2", 0, 60)], latest: "r1" },
  { platform: "darwin", pointsStale: "restart", frames: 1, framesBasis: { x: 0, y: 0, w: 100, h: 100 }, screenshots: [shot("r1", 80, 60)], latest: "r1" },
  { platform: "darwin", windowBounds: { x: 5, y: 5, w: 0, h: 60 } },
  { platform: "linux", screenshots: [shot("r1", 80, 60, { pointBasis: "basis-1" }), shot("r3", 80, 60, { pointBasisMissing: "capture_size_mismatch" })], latest: "r1" },
  { platform: "win32", screenshots: [shot("r4", 80, 60, { pointBasisMissing: "no_proven_origin" })], latest: "r4" },
];
const pointState = (s) => ({
  platform: s.platform,
  ...(s.pointsStale ? { pointsStale: s.pointsStale } : {}),
  ...(s.frames !== undefined ? { frames: F.elementFrames(entryTable[s.frames]) } : {}),
  ...(s.framesBasis ? { framesBasis: s.framesBasis } : {}),
  ...(s.windowBounds ? { windowBounds: s.windowBounds } : {}),
  ...(s.screenshots ? { screenshots: new Map(s.screenshots.map((x) => [x.regionId, x])) } : {}),
  ...(s.latest ? { latestScreenshot: s.screenshots.find((x) => x.regionId === s.latest) } : {}),
  resolveToken: (element) => (typeof element.token === "string" ? element.token : undefined),
});
const pointArgs = [
  {}, { x: 10, y: 20 }, { x: 10.25, y: 20.75 }, { x: -1, y: 5 }, { x: 159, y: 119 }, { x: 160, y: 10 }, { x: "1", y: 2 }, { x: 1, y: null },
  { x: 10, y: 20, coordinate_space: "window_points" }, { x: 99.95, y: 0, coordinate_space: "window_points" }, { x: 10, y: 20, regionId: "r2" },
  { x: 10, y: 20, regionId: "gone" }, { x: 3, y: 4, regionId: "r3" }, { x: 3, y: 4, regionId: "r4" }, { scrollCenter: true }, { scrollCenter: true, x: 1, y: 1 },
  { from_x: 1, from_y: 2, to_x: 30, to_y: 40 }, { from_x: 1, from_y: 2, to_x: 30, to_y: 40, coordinate_space: "window_points" },
  { fromEnd: { elementRef: { token: "tok-2" } }, toEnd: { x: 5, y: 6, coordinate_space: "window_points" } },
  { fromEnd: { x: 1, y: 1 }, toEnd: { elementRef: { token: "missing" } } }, { fromEnd: { x: 1, y: 1 }, toEnd: { x: 2, y: 2 }, x: 3 },
  { element: true }, { element: true, x: 1, y: 2 }, { window_basis: { x: 0 } }, { x: 1, y: 2, capture_id: "c" },
];
const pointMethods = ["click", "right_click", "drag", "scroll", "move_cursor", "type_text", "double_click"];
pointStates.forEach((s, si) => {
  for (const method of pointMethods)
    pointArgs.forEach((args, ai) => {
      record("applyDesktopPointerArgs", [method, ai, si], () => {
        const forwarded = { ...args, ...(args.element ? { element_token: "tok-1" } : {}) };
        delete forwarded.element;
        const result = P.applyDesktopPointerArgs(method, args, forwarded, pointState(s));
        return { result, forwarded };
      });
    });
});
const annotateValues = [undefined, "text", { effect: "confirmed" }, { point: { x: 1, y: 2, unit: "window_points" }, hit: { role: "AXButton", label: " ", identifier: "b1", index: 4 } },
  { point: { x: 1, y: 2, coordinate_space: "screen_points" }, hit: { label: "OK" } }, { point: { x: "1", y: 2, unit: "window_points" } }, { hit: null }];
annotateValues.forEach((value, vi) => {
  for (const wp of [undefined, { x: 7.5, y: 8 }])
    for (const tool of [undefined, "click", "type_text", "double_click"])
      record("annotatePointerResult", [vi, wp ?? null, tool ?? null], () =>
        P.annotatePointerResult({ value, category: "confirmed", evidence: [] }, wp, tool).value ?? null);
});
trees.forEach((tree, n) => {
  for (const bounds of [undefined, { x: 1, y: 2, w: 3, h: 4 }])
    record("treeWindowBasis", [n, bounds ?? null], () => P.treeWindowBasis(F.elementFrames(entryTable[n]), bounds) ?? null);
});
const captureStates = [
  {}, { window_bounds: { x: 10, y: 20, width: 400, height: 300 }, screenshot_scale: 2, capture_id: "cap" },
  { window_bounds: { width: 0, height: "3" }, screenshot_scale: -1 },
  { window_basis: { snapshot_id: "b", capture_width: 800, capture_height: 600, pid: 9, window_id: 4 } },
  { window_basis: { snapshot_id: "b", capture_width: 800, capture_height: 600, pid: 9, window_id: 5 } },
  { window_basis: { snapshot_id: "b", capture_width: 801, capture_height: 600 } }, { window_basis: {} }, { basis_unavailable_reason: "off_screen" },
];
captureStates.forEach((state, ci) => {
  for (const [w, h, iw, ih, mime] of [[800, 600, 800, 600, "image/png"], [800, 600, 800, 600, "image/jpeg"], [800, 600, 801, 600, "image/png"], [0, 600, 0, 600, "image/png"], [333, 251, 333, 251, "image/webp"]])
    for (const window of [undefined, { pid: 9, windowId: 4 }])
      record("buildScreenshotCapture", [ci, w, h, iw, ih, mime, window ?? null], () => {
        idCounter = 0;
        const out = P.buildScreenshotCapture({ callId: 3, targetId: "t", observationId: "o", state, imagePart: { width: iw, height: ih, mimeType: mime, bytes: "QUJD" }, width: w, height: h, ...(window ? { window } : {}) });
        return out ?? null;
      });
});
const pointStatesTable = pointStates;
// Input guards (observe half). The v1 file imports effect's Exit for its batch preflight, which
// inspectTreeElements never touches; the generator swaps that one import line for an empty object.
{
  const src = execFileSync("git", ["-C", v1, "show", V1_COMMIT + ":apps/server/src/screenCode/DesktopInputGuards.ts"], { encoding: "utf8" });
  const swapped = src.replace('import * as Exit from "effect/Exit";', "const Exit = {};");
  if (swapped === src) throw new Error("Exit import not found");
  writeFileSync(join(scratch, "DesktopInputGuards.ts"), swapped);
}
const G = await import(pathToFileURL(join(scratch, "DesktopInputGuards.ts")).href);
const guardTrees = [
  ...trees,
  "- [0] AXWindow \"Finder\"\n  - [1] AXOutline\n    - [2] AXRow\n      - [3] AXTextField \"name.txt\"\n      - [4] AXCell\n  - [5] AXMenuBar\n    - [6] AXMenuItem \"Paste\"\n  - [7] AXTextField \"PathTextField\" [id=PathTextField]",
];
const guardVaried = [];
guardTrees.forEach((tree, n) => {
  const base = n < trees.length ? entryTable[n] : entriesOf(tree, n);
  const varied = base.map((e, i) => ({
    ...e,
    ...(i % 3 === 0 ? { editable: true } : i % 3 === 1 ? { settable: true, focused: true } : {}),
    ...(i % 4 === 0 ? { title: e.label ?? "T" } : {}),
    ...(i % 5 === 1 ? { description: "desc", placeholder: "ph", subrole: "AXSearchField" } : {}),
    ...(i % 6 === 2 && e.label !== undefined ? { value: e.label } : {}),
    ...(i % 7 === 3 && e.label !== undefined ? { value_description: e.label } : {}),
    ...(i % 8 === 7 ? { identifier: "PathTextField" } : {}),
  }));
  guardVaried.push(varied);
  const rows = R.desktopRows(varied, tree);
  for (const [markdown, driverTree] of [[tree, tree], [undefined, undefined], [tree, ""]])
    record("inspectTreeElements", [n, markdown === undefined, driverTree === ""], () =>
      [...G.inspectTreeElements(varied, rows, markdown, driverTree).entries()]);
});
const guardTreeTable = guardTrees;


writeFileSync(out, JSON.stringify({ v1: V1_COMMIT, cases, drafts, entries: entryTable, pointArgs, pointStates: pointStatesTable, annotateValues: annotateValues.map((v) => v ?? null), captureStates, guardTrees: guardTreeTable, guardEntries: guardVaried }) + "\n");
const counts = {};
for (const c of cases) counts[c.fn] = (counts[c.fn] ?? 0) + 1;
console.log("wrote " + cases.length + " cases to " + out, JSON.stringify(counts));

