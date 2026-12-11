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
