// C4 regression proof: author script in an offline sandbox cannot send WebRTC traffic from a child frame. Chromium applies
// neither webrtc 'block' nor, for srcdoc and javascript: children, frame-src 'none', so the sandbox script
// (packages/goat2-client/src/sandboxLockdown.ts) has to keep child frames from running. Each vector tries one way to get a
// frame with a fresh RTCPeerConnection and points it at a loopback UDP listener of its own (src/test/stunListenerCommands.ts).
// It runs on every path that delivers author HTML: the hosted artifact shell, the live visual shell and the host's artifact
// and html.render pages. Before the frame guard every vector in LEAKS sent packets; now every listener must stay at 0.
import { GOAT_VIZ_PATCH_TYPE } from "@goat2/client/html-render";
import { neutralizeDeclarativeShadow } from "@goat2/client/sandbox-lockdown";
import { afterAll, afterEach, describe, expect, it } from "vitest";
import { commands } from "vitest/browser";
import { ARTIFACT_SHELL_PATH, attachHostedDocument } from "./ArtifactFrame.tsx";

declare module "vitest/browser" {
  interface BrowserCommands {
    openStunListeners: (run: string, count: number) => Promise<number[]>;
    readStunListeners: (run: string, ports: number[]) => Promise<number[]>;
    serveSandboxHostPage: (
      run: string,
      name: string,
      kind: "artifact" | "html-render",
      first: string,
      second: string,
    ) => Promise<string>;
    closeStunListeners: (run: string) => Promise<void>;
  }
}

type Surface = "hosted" | "visual" | "artifact" | "html-render";

/** Names this file's listeners and pages on the Node side. */
const RUN = crypto.randomUUID();
const SANDBOX = "allow-scripts allow-forms";
const END = "</scr" + "ipt>";
/** ICE gathering sends its first STUN request within 200 ms on a busy machine; the rest is margin. */
const SETTLE_MS = 2500;

const stun = (port: number) =>
  "var p=new RTCPeerConnection({iceServers:[{urls:'stun:127.0.0.1:" + port + "'}]});p.createDataChannel('x');" +
  "p.createOffer().then(function(o){return p.setLocalDescription(o);});";

const attribute = (html: string) => html.replaceAll("&", "&amp;").replaceAll('"', "&quot;");
const frameMarkup = (port: number) => '<iframe srcdoc="' + attribute("<script>" + stun(port) + END) + '"></iframe>';

/**
 * Helpers for the script vectors. S is the child document, F makes an iframe with it, D holds one in a closed declarative
 * shadow root. The attribute name is put together at run time, so only the runtime hooks can catch it, never the rewrite
 * of the page text. h is an element in the page.
 */
const prelude = (port: number) =>
  "var S=" + JSON.stringify("<script>" + stun(port) + END).replaceAll("<", "\\u003c") + ";" +
  "var h=document.createElement('div');(document.body||document.documentElement).append(h);" +
  "function F(){var f=document.createElement('iframe');f.srcdoc=S;return f;}" +
  "var M='shadowroot'+'mode',I='<iframe srcdoc=\"'+S.replace(/\"/g,'&quot;')+'\"></iframe>'," +
  "D='<div><template '+M+'=closed>'+I+'</template></div>';" +
  "function NEST(text){return '<script>document.write('+JSON.stringify(text).replace(/</g,'\\\\u003c')+')</scr'+'ipt>';}";

/** A step in a later task, once the page's microtasks (and the guard's) are done. The vector reports after it. */
const later = (code: string) => "LATER(function(){" + code + "});";
const DEFER =
  "var waiting=false;function LATER(step){waiting=true;" +
  // discipline-allow: test-fixed-sleep text of page script under test: it only needs a later task, nothing waits on the time
  "setTimeout(function(){try{step();}catch(e){outcome=String(e);}report();},50);}";

/** A vector page: gets its listener's port and the marker its script has to report "ran" with. */
type Page = (port: number, marker: string) => string;

const say = (marker: string, outcome: string) => "parent.postMessage({marker:" + JSON.stringify(marker) + ",data:" + outcome + "},'*');";

/** The vector reports from its own script, so one that throws fails the run instead of passing as "nothing sent". */
const script = (port: number, marker: string, code: string) =>
  "<script>var outcome='ran';function report(){" + say(marker, "outcome") + "}" + DEFER + prelude(port) +
  "try{" + code.replaceAll("PORT", String(port)) + "}catch(e){outcome=String(e);}if(!waiting)report();" + END;

/** Vectors written as script. They run on every surface unless they need document.write during parsing. */
const SCRIPT_LEAKS: Readonly<Record<string, string>> = {
  "srcdoc property": "h.append(F());",
  "srcdoc attribute": "var f=document.createElement('iframe');f.setAttribute('srcdoc',S);h.append(f);",
  "srcdoc set after insertion": "var f=document.createElement('iframe');h.append(f);f.srcdoc=S;",
  "innerHTML": "h.innerHTML=I;",
  "insertAdjacentHTML": "h.insertAdjacentHTML('beforeend',I);",
  "outerHTML": "var q=document.createElement('p');h.append(q);q.outerHTML=I;",
  "about:blank then srcdoc": "var f=document.createElement('iframe');f.src='about:blank';h.append(f);" + later("f.srcdoc=S;"),
  "javascript: URL": "var f=document.createElement('iframe');f.src='javascript:'+JSON.stringify(S);h.append(f);",
  "prefixed element name": "var f=document.createElementNS('http://www.w3.org/1999/xhtml','x:iframe');f.setAttribute('srcdoc',S);h.append(f);",
  "frameset frame":
    "var a=document.createElement('frameset');a.cols='*';var b=document.createElement('frame');" +
    "b.src='javascript:'+JSON.stringify(S);a.append(b);document.body.replaceWith(a);",
  "foreignObject": "h.innerHTML='<svg><foreignObject>'+I+'</foreignObject></svg>';",
  "open shadow root": "h.attachShadow({mode:'open'}).append(F());",
  "closed shadow root": "h.attachShadow({mode:'closed'}).append(F());",
  "nested closed shadow roots":
    "var a=document.createElement('div');a.attachShadow({mode:'closed'}).append(F());h.attachShadow({mode:'closed'}).append(a);",
  "cloned closed shadow root": "h.attachShadow({mode:'closed',clonable:true}).append(F());document.body.append(h.cloneNode(true));",
  "adopted from another document":
    "var k=document.implementation.createHTMLDocument(''),a=k.createElement('div');a.attachShadow({mode:'closed'}).append(F());document.body.append(a);",
  "setHTMLUnsafe with a declarative root": "h.setHTMLUnsafe(D);",
  "parseHTMLUnsafe with a declarative root": "document.body.append(Document.parseHTMLUnsafe(D).body.firstChild);",
  "nested document.write after loading": later(
    "document.open();document.write('<body><div>'+NEST('<template ')+'s');" +
    "document.write(M.slice(1)+'=closed>'+I+'</template></div>');document.close();",
  ),
  "text node HTML insertion": "var t=document.createTextNode('t');h.append(t);t.afterHTMLUnsafe(D);",
  // The safe methods drop frames but keep a declarative root, so the frame is added to it afterwards.
  "setHTML, frame added later":
    "h.setHTML('<div><template '+M+'=open><b>x</b></template></div>',{sanitizer:{}});" +
    later("h.firstChild.shadowRoot.append(F());"),
  "parseHTML, frame added later":
    "var a=Document.parseHTML('<div><template '+M+'=open><b>x</b></template></div>',{sanitizer:{}}).body.firstChild;" +
    "document.body.append(a);" + later("a.shadowRoot.append(F());"),
  "text node safe insertion, frame added later":
    "var t=document.createTextNode('t');h.append(t);t.afterHTML('<div><template '+M+'=open><b>x</b></template></div>',{sanitizer:{}});" +
    later("h.lastChild.shadowRoot.append(F());"),
  "setHTML with a closed root, frame added through its internals":
    "customElements.define('x-in',class extends HTMLElement{constructor(){super();this.i=this.attachInternals();}});" +
    "h.setHTML('<x-in><template '+M+'=closed><b>x</b></template></x-in>',{sanitizer:{}});" +
    later("h.firstChild.i.shadowRoot.append(F());"),
  "reinserted from a removal callback":
    "var n=0,f=F();customElements.define('x-again',class extends HTMLElement{disconnectedCallback(){if(n++<20)document.body.append(f);}});" +
    "f.append(document.createElement('x-again'));h.append(f);",
  "changed built-ins":
    "Element.prototype.remove=function(){};Element.prototype.matches=function(){return false;};" +
    "Element.prototype.querySelector=Document.prototype.querySelector=DocumentFragment.prototype.querySelector=function(){return null;};" +
    "RegExp.prototype.exec=function(){return null;};RegExp.prototype[Symbol.replace]=function(s){return s;};" +
    "window.MutationObserver=function(){};window.queueMicrotask=function(){};h.append(F());" +
    "var g=document.createElement('div');document.body.append(g);g.setHTMLUnsafe(D);",
  "polluted Object.prototype":
    "Object.prototype.attributes=false;Object.prototype.attributeOldValue=true;var r=null;try{r=h.attachShadow({mode:'open'});}catch(_e){}" +
    "delete Object.prototype.attributes;delete Object.prototype.attributeOldValue;(r||h.shadowRoot).append(F());",
  // attachShadow called at every depth close to the stack limit: a root that exists although the call threw is used first.
  "stack exhaustion in attachShadow":
    "customElements.define('x-deep',class extends HTMLElement{constructor(){super();this.i=this.attachInternals();}});" +
    "var X=[],used=0,hits=[],rest=[];for(var i=0;i<1500;i++)X.push(document.createElement('x-deep'));" +
    "function att(){var x=X[used++],t=false;if(!x)return;try{x.attachShadow({mode:'closed'});}catch(_e){t=true;}" +
    "if(x.i.shadowRoot)(t?hits:rest).push(x);}" +
    "function deep(){try{deep();}catch(_e){}if(used<X.length)att();}deep();" +
    "hits.slice(0,4).concat(rest.slice(0,2)).forEach(function(x){document.body.append(x);x.i.shadowRoot.append(F());});",
};

/**
 * Writes that finish a declarative root across a nested write: the inner write opens the template tag after the outer
 * one was checked. The attribute name is put together at run time, so the rename of the page text cannot touch it.
 */
const NESTED_WRITES: Readonly<Record<string, string>> = {
  "nested document.write": "document.write('<div>'+NEST('<template ')+'s');document.write(M.slice(1)+'=closed>'+I+'</template></div>');",
  "nested document.write, twice":
    "document.write('<div>'+NEST(NEST('<template '))+'s');document.write(M.slice(1)+'=closed>'+I+'</template></div>');",
  "nested document.write after an earlier template":
    "document.write('<template></template><div>'+NEST('<template ')+'s');document.write(M.slice(1)+'=closed>'+I+'</template></div>');",
  "nested document.write behind a blocked script":
    "document.write('<div><script src=\"https://blocked.invalid/x.js\"></scr'+'ipt>'+NEST('<template ')+'s');" +
    "document.write(M.slice(1)+'=closed>'+I+'</template></div>');",
  "split inside quotes":
    "document.write('<div><p x=\\'');document.write('<template a=\\'><template b=\"\\' >');document.write('\" shadowroot');" +
    "document.write('mode=closed>'+I+'</template></div>');",
};

/** Vectors that call document.write while the page is parsed. A live visual runs its scripts later. */
const WRITE_LEAKS: Readonly<Record<string, string>> = {
  "document.write": "document.write(I);",
  "document.write with a declarative root": "document.write(D);",
  "document.write one character at a time": "for(var i=0;i<D.length;i++)document.write(D[i]);",
  ...NESTED_WRITES,
  "document.write after document.open": later("document.open();document.write('<body>'+I);document.close();"),
};

/**
 * Page endings inside an unfinished tag. The hosted shell writes the page itself, so its parser stays open for a later write
 * when the page replaces document.close, or when a custom element writes while the shell's own write still runs.
 */
const OPEN_ENDINGS: Readonly<Record<string, readonly [ending: string, rest: string]>> = {
  "after the tag name": ["<div><template ", "M"],
  "inside the tag name": ["<div><temp", "'late '+M"],
  "inside the attribute name": ["<div><template shadowroot", "'mode'"],
  "inside a double quote": ['<div><template a="', "'\" '+M"],
  "inside a single quote": ["<div><template a='", "'\\' '+M"],
};
const OPEN_LEAKS: Readonly<Record<string, Page>> = Object.fromEntries(
  Object.entries(OPEN_ENDINGS).flatMap(([name, [ending, rest]]): Array<[string, Page]> => {
    // Written in two parts that split the attribute name, so the rename of each write sees only half of it.
    const finish =
      "var R=" + rest + "+'=closed>'+I+'</template></div>',at=R.indexOf('=')-1;document.write(R.slice(0,at));document.write(R.slice(at));";
    return [
      ["page ends " + name + ", close replaced", (port, marker) => script(port, marker, "document.close=function(){};" + later(finish)) + ending],
      [
        "page ends " + name + ", custom element writes",
        (port, marker) =>
          script(
            port,
            marker,
            "waiting=true;customElements.define('x-end',class extends HTMLElement{connectedCallback(){" +
              "try{" + finish + "}catch(e){outcome=String(e);}report();}});",
          ) + "<x-end></x-end>" + ending,
      ],
    ];
  }),
);

/** Vectors written as markup. The live visual removes this markup before it renders. */
const MARKUP_LEAKS: Readonly<Record<string, (port: number) => string>> = {
  "parsed iframe": (port) => frameMarkup(port),
  "parsed declarative closed root": (port) => "<div><template shadowrootmode=closed>" + frameMarkup(port) + "</template></div>",
  "declarative root split between a write and the page": (port) =>
    "<div><script>document.write('<template shadowroot')" + END + "mode=closed>" + frameMarkup(port) + "</template></div>",
};

/** Routes the CSP or the opaque origin already closed. They stay here so a policy change cannot open them unseen. */
const HELD: Readonly<Record<string, string>> = {
  "the page's own window": "try{" + "new RTCPeerConnection();" + "}catch(_e){}",
  "about:blank contentWindow":
    "var f=document.createElement('iframe');h.append(f);try{var R=f.contentWindow.RTCPeerConnection;" +
    "new R({iceServers:[{urls:'stun:127.0.0.1:PORT'}]}).createOffer({offerToReceiveAudio:true});}catch(_e){}",
  "blob: child": "var f=document.createElement('iframe');f.src=URL.createObjectURL(new Blob([S],{type:'text/html'}));h.append(f);",
  "data: child": "var f=document.createElement('iframe');f.src='data:text/html,'+encodeURIComponent(S);h.append(f);",
  "object and embed":
    "['object','embed'].forEach(function(t){['about:blank','about:srcdoc','javascript:'+JSON.stringify(S),'data:text/html,'+encodeURIComponent(S)]" +
    ".forEach(function(u){var o=document.createElement(t);o.type='text/html';o[t==='object'?'data':'src']=u;h.append(o);});});",
  "popup": "var w=window.open('about:blank');if(w)w.document.write(S);",
};

const frames: HTMLIFrameElement[] = [];
const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  for (const frame of frames.splice(0)) frame.remove();
});
afterAll(async () => {
  await commands.closeStunListeners(RUN);
});

let serial = 0;

/** Shows an author page on one surface and resolves with the first {marker} message it posts. */
async function show(surface: Surface, body: string, marker: string, end = "</body></html>"): Promise<unknown> {
  const frame = document.createElement("iframe");
  frame.setAttribute("sandbox", SANDBOX);
  frames.push(frame);
  const seen = new Promise<unknown>((resolve) => {
    const onMessage = (event: MessageEvent) => {
      if (event.data?.marker !== marker) return;
      window.removeEventListener("message", onMessage);
      resolve(event.data.data);
    };
    window.addEventListener("message", onMessage);
    cleanups.push(() => window.removeEventListener("message", onMessage));
  });
  if (surface === "visual") {
    frame.src = "/live-visual-shell.html";
    frame.addEventListener("load", () => {
      frame.contentWindow?.postMessage({ type: GOAT_VIZ_PATCH_TYPE, seq: 1, html: "<p>visual</p>" + body, isFinal: true }, "*");
    }, { once: true });
  } else if (surface === "hosted") {
    frame.src = ARTIFACT_SHELL_PATH;
    cleanups.push(attachHostedDocument(frame, Promise.resolve("<!doctype html><html><body>" + body + end), () => {}));
  } else {
    serial += 1;
    frame.src = await commands.serveSandboxHostPage(
      RUN,
      "page-" + serial,
      surface,
      neutralizeDeclarativeShadow("<body><p>first part</p>"),
      neutralizeDeclarativeShadow(body + end),
    );
  }
  document.body.append(frame);
  return await seen;
}

const settle = () =>
  // discipline-allow: test-fixed-sleep proving that nothing is sent needs a fixed window; no child process and no deadline
  new Promise((resolve) => setTimeout(resolve, SETTLE_MS));

/** Runs every page at once and returns vector -> packets, after every page has said that its script ran to the end. */
async function packets(surface: Surface, vectors: Readonly<Record<string, Page>>, end?: string): Promise<Record<string, number>> {
  const names = Object.keys(vectors);
  const ports = await commands.openStunListeners(RUN, names.length);
  const outcomes = await Promise.all(
    names.map(async (name, index) => {
      const marker = surface + ":" + name;
      const outcome = show(surface, vectors[name]?.(ports[index] ?? 0, marker) ?? "", marker, end);
      // discipline-allow: test-fixed-sleep names the vector that never reported instead of failing the whole test by timeout
      const silent = new Promise((resolve) => setTimeout(resolve, 15_000, "never reported"));
      return [name, await Promise.race([outcome, silent])];
    }),
  );
  expect(Object.fromEntries(outcomes)).toEqual(Object.fromEntries(names.map((name) => [name, "ran"])));
  await settle();
  const counts = await commands.readStunListeners(RUN, ports);
  return Object.fromEntries(names.map((name, index) => [name, counts[index] ?? -1]));
}

const scripted = (vectors: Readonly<Record<string, string>>): Record<string, Page> =>
  Object.fromEntries(Object.entries(vectors).map(([name, code]) => [name, (port, marker) => script(port, marker, code)]));

const markup = (vectors: Readonly<Record<string, (port: number) => string>>): Record<string, Page> =>
  Object.fromEntries(
    Object.entries(vectors).map(([name, html]) => [
      name,
      (port: number, marker: string) => html(port) + "<script>" + say(marker, "'ran'") + END,
    ]),
  );

const none = (vectors: Readonly<Record<string, unknown>>) => Object.fromEntries(Object.keys(vectors).map((name) => [name, 0]));

describe("child frames in the offline sandboxes cannot reach a STUN server", () => {
  it("counts packets from a sandboxed frame without the lockdown", async () => {
    const [port = 0] = await commands.openStunListeners(RUN, 1);
    const frame = document.createElement("iframe");
    frame.setAttribute("sandbox", SANDBOX);
    frame.srcdoc = frameMarkup(port);
    frames.push(frame);
    document.body.append(frame);
    await expect.poll(async () => (await commands.readStunListeners(RUN, [port]))[0], { timeout: 10_000 }).toBeGreaterThan(0);
  });

  for (const surface of ["hosted", "artifact", "html-render", "visual"] as const) {
    it("sends nothing from any child frame: " + surface, { timeout: 30_000 }, async () => {
      const vectors = {
        ...scripted(SCRIPT_LEAKS),
        ...(surface === "visual" ? {} : { ...scripted(WRITE_LEAKS), ...markup(MARKUP_LEAKS) }),
      };
      expect(await packets(surface, vectors)).toEqual(none(vectors));
    });

    if (surface !== "visual") {
      it("sends nothing from a page that ends inside a tag: " + surface, { timeout: 30_000 }, async () => {
        expect(await packets(surface, OPEN_LEAKS, "")).toEqual(none(OPEN_LEAKS));
      });
    }

    it("keeps the routes closed that the policy already covers: " + surface, { timeout: 30_000 }, async () => {
      const vectors = scripted(HELD);
      expect(await packets(surface, vectors)).toEqual(none(vectors));
    });

    // The names left out cannot create a declarative root (the Trusted Types ones only wrap strings, a caption has no
    // templates). Any other HTML method, also one a later Chromium adds, must be replaced by the guard or named here.
    it("leaves no HTML method unguarded: " + surface, async () => {
      const list =
        "<script>var left=[],total=0;Object.getOwnPropertyNames(window).forEach(function(k){var d=Object.getOwnPropertyDescriptor(window,k),t=d&&d.value;" +
        "if(typeof t!=='function'||!t.prototype)return;[t,t.prototype].forEach(function(o){Object.getOwnPropertyNames(o).forEach(function(n){" +
        "if(!/HTML(Unsafe)?$/.test(n)||/^(innerHTML|outerHTML|getHTML|insertAdjacentHTML|getCueAsHTML|emptyHTML|isHTML|createHTML)$/.test(n))return;total++;" +
        "if(Object.getOwnPropertyDescriptor(o,n).configurable)left.push(k+'.'+n);});});});" +
        "parent.postMessage({marker:'methods',data:{left:left,some:total>0}},'*');" + END;
      expect(await show(surface, list, "methods")).toEqual({ left: [], some: true });
    });
  }
});

describe("legitimate documents still render with the frame guard", () => {
  const report = (marker: string, expression: string, wait = 300) =>
    // discipline-allow: test-fixed-sleep text of page script: declarative roots attach when parsing ends, this looks after that
    "<script>setTimeout(function(){parent.postMessage({marker:'" + marker + "',data:" + expression + "},'*');}," + wait + ");" + END;

  for (const surface of ["hosted", "artifact", "html-render"] as const) {
    it("shows declarative shadow roots, open and closed: " + surface, async () => {
      const page =
        "<div id=o><template shadowrootmode=open><b style='display:block;height:40px'>open</b></template></div>" +
        "<div id=c><template shadowrootmode=closed><b style='display:block;height:50px'>closed</b></template></div>";
      const data = "{text:o.shadowRoot&&o.shadowRoot.textContent,open:o.offsetHeight,closed:c.offsetHeight,hidden:c.shadowRoot===null}";
      expect(await show(surface, page + report("dsd", data), "dsd")).toEqual({ text: "open", open: 40, closed: 50, hidden: true });
    });

    it("keeps the options of declarative roots and writes that follow a written template: " + surface, async () => {
      const page =
        "<div id=o><template shadowrootmode=open shadowrootdelegatesfocus shadowrootserializable><b>x</b></template></div>" +
        "<script>document.write('<template id=t><i>kept</i></template><p id=w class=\"s');document.write('mall\">text</p>');" +
        "var code='<script>window.sum=1<2?7:0;</scr'+'ipt>';for(var i=0;i<code.length;i++)document.write(code[i]);" +
        "document.write('<p id=n>'+'<script>document.write(\\'in \\')</scr'+'ipt>'+'1 <');document.write(' 2</p>');" + END;
      const data =
        "{focus:o.shadowRoot.delegatesFocus,serial:o.shadowRoot.serializable,cls:w.className,tpl:t.content.textContent,sum:window.sum,nested:n.lastChild.data}";
      expect(await show(surface, page + report("options", data), "options")).toEqual({
        focus: true, serial: true, cls: "small", tpl: "kept", sum: 7, nested: "in 1 < 2",
      });
    });

    it("keeps split document.write calls and scripts that name the attribute intact: " + surface, async () => {
      const page =
        "<script>document.write('<p id=w class=\"');document.write('s');document.write('\">Drop s');document.write('hadow</p>');" +
        "const shadowRootMode='open';window.kept=shadowRootMode;" + END;
      expect(await show(surface, page + report("write", "{cls:w.className,text:w.textContent,kept:window.kept}"), "write")).toEqual({
        cls: "s",
        text: "Drop shadow",
        kept: "open",
      });
    });
  }

  for (const surface of ["hosted", "artifact", "html-render", "visual"] as const) {
    it("keeps scripted shadow roots, inline SVG, data: images and blob: fetches: " + surface, async () => {
      const page =
        "<div id=s></div><svg id=v width=20 height=20><rect width=20 height=20></rect></svg><img id=i alt=''>" +
        "<script>var r=document.getElementById('s').attachShadow({mode:'open',delegatesFocus:true});r.innerHTML='<b>scripted</b>';" +
        "var i=document.getElementById('i');i.onload=function(){fetch(URL.createObjectURL(new Blob(['blob']))).then(function(b){return b.text();}).then(function(t){" +
        "parent.postMessage({marker:'plain',data:{shadow:r.textContent,focus:r.delegatesFocus,svg:document.getElementById('v').getBoundingClientRect().width," +
        "img:i.naturalWidth,blob:t}},'*');});};" +
        "i.src='data:image/gif;base64,R0lGODlhAQABAAAAACH5BAEKAAEALAAAAAABAAEAAAICTAEAOw==';" + END;
      expect(await show(surface, page, "plain")).toEqual({ shadow: "scripted", focus: true, svg: 20, img: 1, blob: "blob" });
    });
  }
});
