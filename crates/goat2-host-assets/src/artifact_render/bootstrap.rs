//! Scripts put at the start of a rendered artifact, ahead of its own code and after the network
//! lockdown (super::lockdown): the `window.goat` bridges a frame was granted, and the document a guest
//! or an offline reader gets, where no bridge answers.

use base64::Engine as _;
use goat2_contracts::{ArtifactKind, ArtifactRenderCapabilities};

use super::lockdown::{egress_lockdown_bootstrap, neutralize_declarative_shadow};

/// The bridges one frame gets. The last three are for the frames of apps.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameBridges {
    pub storage: bool,
    pub ai: bool,
    pub composer: bool,
    pub tools: bool,
    /// The page says that the person did something in it, and never what.
    pub input: bool,
}

impl FrameBridges {
    pub(super) fn any(self) -> bool {
        self != Self::default()
    }
}

impl From<ArtifactRenderCapabilities> for FrameBridges {
    fn from(granted: ArtifactRenderCapabilities) -> Self {
        Self {
            storage: granted.storage,
            ai: granted.ai,
            ..Self::default()
        }
    }
}

/// The `window.goat` bootstrap put at the start of a frame whose handle grants a bridge.
/// It runs before any of the artifact's own script: it makes one `MessageChannel`, keeps one end
/// and sends the other to its parent at the exact shell origin with its hello, so the port belongs
/// to this document only (a document the frame navigates to later cannot reach it). The frame never
/// sees the bridge handle; the shell adds it. Protocol: frame -> parent
/// `{type: "goat.bridge.hello", bridges: ["storage", "ai"]}` with the port; frame -> port
/// `{type: "goat.storage" | "goat.ai" | "goat.composer", id, op, args}`; port -> frame
/// `{id, ok, value?, code?}`. Port -> frame without an `id`: `goat.storage.event` for a change of the
/// storage, `goat.tool.call`, which the frame answers with `goat.tool.result` (a page younger than ten seconds first
/// waits for its app to register the tool, and one that was not drawn first waits for its layout, a second at most),
/// `{type: "goat.page.visibility", hidden}` when the page is about to end, which it confirms with `goat.page.visibility.heard`, and
/// `{type: "goat.shell", storage: 2}` from a shell that knows revisions. An older one would drop the revision
/// of a write and so replace newer text, so without it no call with a revision leaves the page. The
/// shell takes only the first hello of a frame, before its first load, from that frame's window.
///
/// The hello brings a second port, on which the page of an app says when the person pressed it, and that it has the focus.
/// GOAT gives it the keyboard on that word. The app can reach the first port, as the target of an event that its own code
/// handles. No event ever comes on the second one.
pub fn bridge_bootstrap(shell_origin: &str, granted: impl Into<FrameBridges>) -> String {
    let granted = granted.into();
    let origin = serde_json::to_string(shell_origin).unwrap_or_else(|_| "\"\"".into());
    let origin = origin.replace('<', "\\u003c").replace('>', "\\u003e");
    let mut bridges = Vec::new();
    let mut objects = String::new();
    if granted.storage {
        bridges.push("\"storage\"");
        objects.push_str(
            "var changed=[];listen[\"goat.storage.event\"]=function(m){if(m.event!==\"kv_changed\")return;changed.slice().forEach(function(f){try{f({key:m.key,rev:m.rev,op:m.op,source:m.source});}catch(e){setTimeout(function(){throw e;});}});};function current(send){if(known)return send();return new Promise(function(resolve,reject){var t=setTimeout(function(){waiting=waiting.filter(function(f){return f!==go;});reject(new Error(\"revisions_unsupported\"));},10000);function go(){clearTimeout(t);send().then(resolve,reject);}waiting.push(go);});}var known=false,waiting=[];listen[\"goat.shell\"]=function(m){if(known||m.storage!==2)return;known=true;waiting.splice(0).forEach(function(f){f();});};function write(op,args,o){var rev=o&&o.expectedRev;if(rev!==undefined&&rev!==null){if(!Number.isSafeInteger(rev)||rev<0)return Promise.reject(new Error(\"invalid_request\"));args.expectedRev=rev;if(op===\"set\"&&o.keepConflict===true)args.keepConflict=true;return current(function(){return call(\"goat.storage\",op,args);});}return call(\"goat.storage\",op,args);}var storage=Object.freeze({get:function(k){return call(\"goat.storage\",\"get\",{key:String(k)});},getWithRev:function(k){return current(function(){return call(\"goat.storage\",\"getWithRev\",{key:String(k)});});},set:function(k,v,o){return write(\"set\",{key:String(k),value:String(v)},o);},delete:function(k,o){return write(\"delete\",{key:String(k)},o);},keys:function(p){return call(\"goat.storage\",\"keys\",p===undefined||p===null?{}:{prefix:String(p)});},onChange:function(f){if(typeof f!==\"function\")throw new TypeError(\"onChange needs a function\");changed.push(f);return function(){changed=changed.filter(function(g){return g!==f;});};}});add(\"storage\",storage);",
        );
    }
    if granted.ai {
        bridges.push("\"ai\"");
        objects.push_str(
            "var ai=Object.freeze({complete:function(p){return call(\"goat.ai\",\"complete\",{prompt:String(p)});},json:function(p,s){var a={prompt:String(p)};if(s!==undefined&&s!==null){try{a.schema=JSON.parse(JSON.stringify(s));}catch(_){return Promise.reject(new Error(\"invalid_request\"));}}return call(\"goat.ai\",\"json\",a);},limits:function(){return call(\"goat.ai\",\"limits\",{});}});add(\"ai\",ai);",
        );
    }
    if granted.composer {
        bridges.push("\"composer\"");
        objects.push_str(
            "add(\"composer\",Object.freeze({attachChip:function(c){var chip;try{chip=JSON.parse(JSON.stringify(c));}catch(_){return Promise.reject(new Error(\"invalid_request\"));}return call(\"goat.composer\",\"attachChip\",{chip:chip}).then(function(){});}}));",
        );
    }
    if granted.tools {
        bridges.push("\"tools\"");
        objects.push_str(
            "var tools=new Map(),early=[];function again(m){var at=early.indexOf(m);if(at<0)return;early.splice(at,1);run(m);}var held=[];function laid(){var root=document.documentElement;return !root||root.getClientRects().length>0;}listen[\"goat.tool.call\"]=function(m){if(!held.length&&laid()){run(m);return;}if(held.push(m)>1)return;var end=performance.now()+1e3;(function look(){if(!laid()&&performance.now()<end)setTimeout(look,4);else held.splice(0).forEach(run);})();};function run(m){function reply(r){r.type=\"goat.tool.result\";r.callId=m.callId;port.postMessage(r);}var f=tools.get(m.name),left=1e4-performance.now();if(!f&&left>0&&!m.late){m.late=true;early.push(m);setTimeout(function(){again(m);},left);return;}if(!f){reply({ok:false,code:\"app_tool_unavailable\",message:\"No handler registered\"});return;}new Promise(function(resolve){resolve(f(m.args));}).then(function(v){reply({ok:true,value:v===undefined?null:v});}).catch(function(e){reply({ok:false,code:e&&typeof e.code===\"string\"?e.code:\"tool_failed\",message:String(e&&e.message||e)});});}add(\"tools\",Object.freeze({handle:function(name,f){if(typeof f!==\"function\")throw new TypeError(\"handle needs a function\");name=String(name);tools.set(name,f);early.slice().forEach(function(m){if(m.name===name)again(m);});return function(){if(tools.get(name)===f)tools.delete(name);};}}));",
        );
    }
    if granted.input {
        bridges.push("\"input\"");
        // Many apps store an open text field only once their page is hidden, and behind a locked screen no system says so.
        // The page has one state, its own or the one it was told, and only the first event after a change reaches the app.
        objects.push_str(
            "(function(){var doc=document,apply=Reflect.apply,fire=EventTarget.prototype.dispatchEvent,Change=Event,own=Object.getOwnPropertyDescriptor(Document.prototype,\"visibilityState\").get,away=false,mine=null;\
function state(){return away?\"hidden\":apply(own,doc,[]);}var said=state();\
Object.defineProperty(doc,\"visibilityState\",{get:state,enumerable:true,configurable:true});\
Object.defineProperty(doc,\"hidden\",{get:function(){return state()!==\"visible\";},enumerable:true,configurable:true});\
addEventListener(\"visibilitychange\",function(e){if(!e.isTrusted&&e!==mine)return;if(state()===said)e.stopImmediatePropagation();else said=state();},true);\
listen[\"goat.page.visibility\"]=function(m){away=m.hidden===true;if(state()!==said){mine=new Change(\"visibilitychange\",{bubbles:true});apply(fire,doc,[mine]);}port.postMessage({type:\"goat.page.visibility.heard\"});};})();",
        );
        // Ahead of the app, with everything it could replace taken first. keepTypingFocus.ts gives the keys back too late for
        // a syllable, so what moves the focus finds the page inert unless the person is in it. By a style sheet: an attribute
        // would wake a MutationObserver of the app, which can make the same call again, without end. Only a pointer is a
        // press: `label.click()` makes a trusted click, and a key can come from somebody whose keyboard the page just took.
        objects.push_str(
            "(function(){var of=Object.getOwnPropertyDescriptor,apply=Reflect.apply,target=of(Event.prototype,\"target\").get,stamp=of(Event.prototype,\"timeStamp\").get,still=null,now=performance.now.bind(performance),has=document.hasFocus.bind(document),pressed=-1e4;\
function may(){return has()||now()-pressed<500;}\
addEventListener(\"pointerdown\",function(e){if(!e.isTrusted)return;pressed=now();if(tell)tell(now()-apply(stamp,e,[]));},true);\
addEventListener(\"focus\",function(e){if(e.isTrusted&&tell&&apply(target,e,[])===window)tell(\"focus\");},true);\
addEventListener(\"blur\",function(e){if(apply(target,e,[])===window)pressed=-1e4;},true);\
[\"HTMLElement\",\"SVGElement\",\"MathMLElement\"].forEach(function(n){if(!window[n])return;var own=window[n].prototype.focus;window[n].prototype.focus=function(o){if(may())apply(own,this,[o]);};});\
if(window.CSS&&CSS.supports(\"interactivity\",\"inert\")){still=new CSSStyleSheet();still.replaceSync(\"*{interactivity:inert!important}\");}\
function quiet(type,names,only){var on=window[type]&&window[type].prototype;names.forEach(function(name){var own=on&&on[name];if(own)on[name]=function(e){if(!still||may()||only&&!(e&&e.type===only))return apply(own,this,arguments);var near=this&&this.getRootNode&&this.getRootNode(),roots=[document];if(near!==document&&near&&near.adoptedStyleSheets)roots.push(near);roots.forEach(function(r){r.adoptedStyleSheets.push(still);});try{return apply(own,this,arguments);}finally{roots.forEach(function(r){var all=r.adoptedStyleSheets,at=all.lastIndexOf(still);if(at>=0)all.splice(at,1);});}};});}\
quiet(\"HTMLDialogElement\",[\"show\",\"showModal\",\"close\",\"requestClose\"]);quiet(\"HTMLElement\",[\"click\",\"showPopover\",\"hidePopover\",\"togglePopover\"]);quiet(\"HTMLInputElement\",[\"select\",\"reportValidity\"]);quiet(\"HTMLTextAreaElement\",[\"select\",\"reportValidity\"]);quiet(\"HTMLSelectElement\",[\"reportValidity\"]);quiet(\"HTMLButtonElement\",[\"reportValidity\"]);quiet(\"ElementInternals\",[\"reportValidity\"]);quiet(\"HTMLFormElement\",[\"reportValidity\",\"requestSubmit\"]);quiet(\"EventTarget\",[\"dispatchEvent\"],\"click\");\
window.focus=function(){};var dragged=false;function told(changed){return function(e){if(e.isTrusted&&port)port.postMessage({type:\"goat.page.input\",changed:changed});};}[\"keydown\",\"pointerdown\"].forEach(function(t){addEventListener(t,told(false),true);});[\"input\",\"paste\",\"cut\",\"drop\",\"compositionend\"].forEach(function(t){addEventListener(t,told(true),true);});addEventListener(\"pointerdown\",function(){dragged=false;},true);addEventListener(\"pointermove\",function(e){if(e.buttons&&!dragged){dragged=true;told(true)(e);}},true);})();",
        );
    }
    let bridges = bridges.join(",");
    format!(
        "<script>(function(){{\"use strict\";var shell={origin};var seq=0,pending=new Map(),port=null,tell=null,listen=Object.create(null);\
function settle(m){{var p=pending.get(m.id);if(!p)return;pending.delete(m.id);if(m.ok)p.resolve(m.value);else{{var e=new Error(typeof m.code===\"string\"?m.code:p.failed);if(typeof m.conflictKey===\"string\")e.conflictKey=m.conflictKey;p.reject(e);}}}}\
try{{var ch=new MessageChannel(),say=new MessageChannel();port=ch.port1;tell=say.port1.postMessage.bind(say.port1);port.onmessage=function(ev){{var m=ev.data;if(!m)return;if(typeof m.id===\"number\")settle(m);else if(typeof m.type===\"string\"&&listen[m.type])listen[m.type](m);}};window.parent.postMessage({{type:\"goat.bridge.hello\",bridges:[{bridges}]}},shell,[ch.port2,say.port2]);}}catch(_){{port=null;tell=null;}}\
function call(type,op,args){{var name=type.slice(5);return new Promise(function(resolve,reject){{if(!port){{reject(new Error(name+\"_unavailable\"));return;}}var id=++seq;pending.set(id,{{resolve:resolve,reject:reject,failed:name+\"_failed\"}});port.postMessage({{type:type,id:id,op:op,args:args}});}});}}\
var goat=window.goat||{{}};function add(name,value){{try{{Object.defineProperty(goat,name,{{value:value,enumerable:true}});}}catch(_){{}}}}\
{objects}window.goat=goat;}})();</script>"
    )
}

/// `window.goat` where no bridge answers: values live as long as the page, and a model is never asked.
const NO_BRIDGE: &str = concat!(
    "<script>(function(){\"use strict\";var kept=new Map(),goat=window.goat||{};",
    "function no(){return Promise.reject(new Error(\"no_live_channel\"));}",
    "function add(name,value){try{Object.defineProperty(goat,name,{value:Object.freeze(value),enumerable:true});}catch(_){}}",
    "function rev(k,o){k=String(k);var now=kept.has(k)?kept.get(k)[1]:0;if(o&&typeof o.expectedRev===\"number\"&&o.expectedRev!==now)throw new Error(\"conflict\");return now;}add(\"storage\",{get:function(k){k=String(k);return Promise.resolve(kept.has(k)?kept.get(k)[0]:null);},getWithRev:function(k){k=String(k);return Promise.resolve(kept.has(k)?{value:kept.get(k)[0],rev:kept.get(k)[1]}:null);},set:function(k,v,o){try{var next=rev(k,o)+1;kept.set(String(k),[String(v),next]);return Promise.resolve({rev:next});}catch(e){return Promise.reject(e);}},delete:function(k,o){try{rev(k,o);return Promise.resolve(kept.delete(String(k)));}catch(e){return Promise.reject(e);}},keys:function(p){return Promise.resolve(Array.from(kept.keys()).filter(function(k){return k.indexOf(String(p||\"\"))===0;}));},onChange:function(){return function(){};}});",
    "add(\"ai\",{complete:no,json:no,limits:no});window.goat=goat;})();</script>"
);

/// The document a guest's frame shows for a shared copy; none for a kind that is read as text.
pub fn guest_document(kind: &ArtifactKind, text: &str) -> Option<String> {
    match kind {
        ArtifactKind::Html => Some(with_bootstrap(
            &neutralize_declarative_shadow(text),
            &format!("{}{NO_BRIDGE}", egress_lockdown_bootstrap()),
        )),
        // An image element never runs a script the drawing carries.
        ArtifactKind::Svg => Some(format!(
            "<!doctype html><meta charset=\"utf-8\"><style>html,body{{height:100%;margin:0}}body{{display:grid;place-items:center}}img{{max-width:100%;max-height:100%}}</style><img alt=\"\" src=\"data:image/svg+xml;base64,{}\">",
            base64::engine::general_purpose::STANDARD.encode(text)
        )),
        _ => None,
    }
}

/// `html` with `script` at its very start, or right after a leading `<!doctype ...>` so the
/// document keeps its standards mode.
pub(super) fn with_bootstrap(html: &str, script: &str) -> String {
    let trimmed = html.trim_start_matches(['\u{feff}', ' ', '\t', '\r', '\n']);
    let lead = html.len() - trimmed.len();
    let doctype_end = trimmed
        .get(..9)
        .filter(|head| head.eq_ignore_ascii_case("<!doctype"))
        .and_then(|_| trimmed.find('>'))
        .map(|end| lead + end + 1);
    let at = doctype_end.unwrap_or(0);
    let mut out = String::with_capacity(html.len() + script.len());
    out.push_str(&html[..at]);
    out.push_str(script);
    out.push_str(&html[at..]);
    out
}
