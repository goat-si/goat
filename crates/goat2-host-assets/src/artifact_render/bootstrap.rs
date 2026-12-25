//! Scripts put at the start of a rendered artifact, ahead of its own code: the network lockdown every
//! frame gets, the `window.goat` bridges a frame was granted, and the document a guest or an offline
//! reader gets, where no bridge answers.

use base64::Engine as _;
use goat2_contracts::{ArtifactKind, ArtifactRenderCapabilities};

/// Zero-exfil runtime lockdown script prepended to every rendered artifact HTML document ahead of
/// author code. Neutralizes WebRTC, Workers, WebSocket, EventSource, sendBeacon, serviceWorker,
/// mediaDevices, window.open, and network fetch/XHR egress while keeping inline data:/blob: and
/// MessageChannel/postMessage storage bridges intact. Idempotent via `__goatSandboxEgressLocked`.
pub fn egress_lockdown_bootstrap() -> &'static str {
    concat!(
        "<script>(function(){\"use strict\";",
        "var d=Object.getOwnPropertyDescriptor(window,\"__goatSandboxEgressLocked\");if(d&&d.value===true&&d.configurable===false&&d.writable===false)return;",
        "var def=Object.defineProperty,refApply=Reflect.apply;",
        "function lock(obj,key,val){if(!obj)return;try{delete obj[key];}catch(_e){}try{def(obj,key,{value:val,writable:false,configurable:false,enumerable:false});}catch(_e){}}",
        "lock(window,\"__goatSandboxEgressLocked\",true);",
        "function isBlockedUrl(raw){var s=String(raw==null?\"\":raw).replace(/[\\u0000-\\u0020]+/g,\"\").toLowerCase();return s.indexOf(\"//\")===0||/^(?:https?:|wss?:)/.test(s);}",
        "var blockedGlobals=[\"RTCPeerConnection\",\"webkitRTCPeerConnection\",\"mozRTCPeerConnection\",\"RTCDataChannel\",\"Worker\",\"SharedWorker\",\"WebSocket\",\"EventSource\"];",
        "for(var i=0;i<blockedGlobals.length;i++){lock(window,blockedGlobals[i],undefined);}",
        "lock(window,\"open\",function(){return null;});",
        "if(typeof navigator!==\"undefined\"&&navigator){lock(navigator,\"serviceWorker\",undefined);lock(navigator,\"mediaDevices\",undefined);lock(navigator,\"sendBeacon\",function(){return false;});}",
        "if(typeof window.fetch===\"function\"){var origFetch=window.fetch;lock(window,\"fetch\",function(input,init){var u=typeof input===\"string\"?input:(input&&typeof input===\"object\"&&\"url\" in input?input.url:String(input));if(isBlockedUrl(u)){return Promise.reject(new TypeError(\"Sandbox network egress blocked\"));}return refApply(origFetch,this,[input,init]);});}",
        "if(typeof window.XMLHttpRequest===\"function\"&&window.XMLHttpRequest.prototype&&typeof window.XMLHttpRequest.prototype.open===\"function\"){var origOpen=window.XMLHttpRequest.prototype.open;lock(window.XMLHttpRequest.prototype,\"open\",function(method,url){if(isBlockedUrl(url)){throw new TypeError(\"Sandbox network egress blocked\");}return refApply(origOpen,this,arguments);});}",
        "})();</script>"
    )
}

/// The `window.goat` bootstrap put at the start of a frame whose handle grants a bridge.
/// It runs before any of the artifact's own script: it makes one `MessageChannel`, keeps one end
/// and sends the other to its parent at the exact shell origin with its hello, so the port belongs
/// to this document only (a document the frame navigates to later cannot reach it). The frame never
/// sees the bridge handle; the shell adds it. Protocol: frame -> parent
/// `{type: "goat.bridge.hello", bridges: ["storage", "ai"]}` with the port; frame -> port
/// `{type: "goat.storage" | "goat.ai", id, op, args}`; port -> frame `{id, ok, value?, code?}`. The
/// shell takes only the first hello of a frame, before its first load, from that frame's window.
pub fn bridge_bootstrap(shell_origin: &str, granted: ArtifactRenderCapabilities) -> String {
    let origin = serde_json::to_string(shell_origin).unwrap_or_else(|_| "\"\"".into());
    let origin = origin.replace('<', "\\u003c").replace('>', "\\u003e");
    let mut bridges = Vec::new();
    let mut objects = String::new();
    if granted.storage {
        bridges.push("\"storage\"");
        objects.push_str(
            "var storage=Object.freeze({get:function(k){return call(\"goat.storage\",\"get\",{key:String(k)});},set:function(k,v){return call(\"goat.storage\",\"set\",{key:String(k),value:String(v)});},delete:function(k){return call(\"goat.storage\",\"delete\",{key:String(k)});},keys:function(){return call(\"goat.storage\",\"keys\",{});}});add(\"storage\",storage);",
        );
    }
    if granted.ai {
        bridges.push("\"ai\"");
        objects.push_str(
            "var ai=Object.freeze({complete:function(p){return call(\"goat.ai\",\"complete\",{prompt:String(p)});},json:function(p,s){var a={prompt:String(p)};if(s!==undefined&&s!==null){try{a.schema=JSON.parse(JSON.stringify(s));}catch(_){return Promise.reject(new Error(\"invalid_request\"));}}return call(\"goat.ai\",\"json\",a);},limits:function(){return call(\"goat.ai\",\"limits\",{});}});add(\"ai\",ai);",
        );
    }
    let bridges = bridges.join(",");
    format!(
        "<script>(function(){{\"use strict\";var shell={origin};var seq=0,pending=new Map(),port=null;\
function settle(m){{var p=pending.get(m.id);if(!p)return;pending.delete(m.id);if(m.ok)p.resolve(m.value);else p.reject(new Error(typeof m.code===\"string\"?m.code:p.failed));}}\
try{{var ch=new MessageChannel();port=ch.port1;port.onmessage=function(ev){{var m=ev.data;if(m&&typeof m.id===\"number\")settle(m);}};window.parent.postMessage({{type:\"goat.bridge.hello\",bridges:[{bridges}]}},shell,[ch.port2]);}}catch(_){{port=null;}}\
function call(type,op,args){{var name=type===\"goat.ai\"?\"ai\":\"storage\";return new Promise(function(resolve,reject){{if(!port){{reject(new Error(name+\"_unavailable\"));return;}}var id=++seq;pending.set(id,{{resolve:resolve,reject:reject,failed:name+\"_failed\"}});port.postMessage({{type:type,id:id,op:op,args:args}});}});}}\
var goat=window.goat||{{}};function add(name,value){{try{{Object.defineProperty(goat,name,{{value:value,enumerable:true}});}}catch(_){{}}}}\
{objects}window.goat=goat;}})();</script>"
    )
}

/// `window.goat` where no bridge answers: values live as long as the page, and a model is never asked.
const NO_BRIDGE: &str = concat!(
    "<script>(function(){\"use strict\";var kept=new Map(),goat=window.goat||{};",
    "function no(){return Promise.reject(new Error(\"no_live_channel\"));}",
    "function add(name,value){try{Object.defineProperty(goat,name,{value:Object.freeze(value),enumerable:true});}catch(_){}}",
    "add(\"storage\",{get:function(k){k=String(k);return Promise.resolve(kept.has(k)?kept.get(k):null);},set:function(k,v){kept.set(String(k),String(v));return Promise.resolve(null);},delete:function(k){return Promise.resolve(kept.delete(String(k)));},keys:function(){return Promise.resolve(Array.from(kept.keys()));}});",
    "add(\"ai\",{complete:no,json:no,limits:no});window.goat=goat;})();</script>"
);

/// The document a guest's frame shows for a shared copy; none for a kind that is read as text.
pub fn guest_document(kind: &ArtifactKind, text: &str) -> Option<String> {
    match kind {
        ArtifactKind::Html => Some(with_bootstrap(
            text,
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
