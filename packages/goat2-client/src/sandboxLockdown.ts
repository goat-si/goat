// Standalone entry (@goat2/client/sandbox-lockdown): kept out of the main bundle so it loads only for sandboxes.

// Removes child frames in a microtask before commit (Chromium ignores `webrtc 'block'` and `frame-src` on `srcdoc`/`javascript:`).
// Forces non-clonable shadow roots observed pre-attach, and renames declarative `shadowrootmode` (and prefixes `<template`
// in `document.write`) so closed shadow roots cannot evade observation; keeps private built-in copies and null-proto options.
const SANDBOX_FRAME_GUARD_LINES = [
  '(function(){"use strict";',
  'var MO=window.MutationObserver;if(!MO||typeof document==="undefined"||typeof Element==="undefined"||!Element.prototype.attachShadow)return;',
  'var def=Object.defineProperty,desc=Object.getOwnPropertyDescriptor,names=Object.getOwnPropertyNames,run=Reflect.apply;',
  'var mark=desc(window,"__goatSandboxFrameGuard");if(mark&&mark.value===true&&mark.configurable===false&&mark.writable===false)return;',
  'function lock(obj,key,val){def(obj,key,{value:val,writable:false,configurable:false,enumerable:false});}',
  'function getter(type,key){return desc(type.prototype,key).get;}',
  'var EP=Element.prototype,DP=Document.prototype,FP=DocumentFragment.prototype,RP=RegExp.prototype;',
  'var attach=EP.attachShadow,remove=EP.remove,getAttr=EP.getAttribute,dropAttr=EP.removeAttribute,matches=EP.matches,findIn=EP.querySelector,findDoc=DP.querySelector,findRoot=FP.querySelector,append=FP.append;',
  'var observe=MO.prototype.observe,later=window.queueMicrotask,replace=RP[Symbol.replace],exec=RP.exec,lower=String.prototype.toLowerCase;',
  'var parentOf=getter(Node,"parentNode"),typeOf=getter(Node,"nodeType"),contentOf=getter(HTMLTemplateElement,"content"),stateOf=getter(Document,"readyState"),addedOf=getter(MutationRecord,"addedNodes"),countOf=getter(NodeList,"length");',
  'var FRAMES="iframe,frame,fencedframe",ROOTS="template[shadowrootmodx]",ANY=FRAMES+","+ROOTS;',
  'function sealed(re,flags){def(re,"exec",{value:exec});def(re,"flags",{value:flags});return re;}',
  'var modeName=sealed(/(shadowrootmod)e/gi,"gi"),openTag=sealed(/(<template)(?=[\\s\\/>])/gi,"gi"),cutTag=sealed(/<(?:t(?:e(?:m(?:p(?:l(?:a(?:te?)?)?)?)?)?)?)?$/i,"i"),slice=String.prototype.slice,held="",heldFor=null;',
  'function clean(html){return run(replace,modeName,[html,"$1x"]);}',
  'function has(el,name){return run(getAttr,el,["shadowroot"+name])!==null;}',
  'function sweep(root,find){var el,mode,host,made;while((el=run(find,root,[FRAMES])))run(remove,el,[]);',
  'if(run(stateOf,document,[])!=="loading")while((el=run(find,root,[ROOTS]))){mode=run(lower,run(getAttr,el,["shadowrootmodx"]),[]);run(dropAttr,el,["shadowrootmodx"]);if(mode!=="open"&&mode!=="closed")continue;host=run(parentOf,el,[]);try{made=run(attachGuarded,host,[{__proto__:null,mode:mode,delegatesFocus:has(el,"delegatesfocus"),serializable:has(el,"serializable")}]);run(append,made,[run(contentOf,el,[])]);run(remove,el,[]);}catch(_e){}}}',
  'function watch(root,find){run(observe,new MO(function(records){for(var i=0;i<records.length;i++){var list=run(addedOf,records[i],[]),n=run(countOf,list,[]);for(var j=0;j<n;j++)if(run(typeOf,list[j],[])===1&&(run(matches,list[j],[ANY])||run(findIn,list[j],[ANY]))){sweep(root,find);return;}}}),[root,{__proto__:null,childList:true,subtree:true}]);sweep(root,find);}',
  'function attachGuarded(init){var made=null,opts={__proto__:null,mode:init.mode,clonable:false},v;if((v=init.delegatesFocus)!==undefined)opts.delegatesFocus=v;if((v=init.slotAssignment)!==undefined)opts.slotAssignment=v;if((v=init.serializable)!==undefined)opts.serializable=v;if((v=init.customElementRegistry)!==undefined)opts.customElementRegistry=v;run(later,window,[function(){if(made)watch(made,findRoot);}]);made=run(attach,this,[opts]);return made;}',
  'function guardWrite(end){var orig=DP.write;return function(){var html=heldFor===this?held:"";for(var i=0;i<arguments.length;i++)html+=`${arguments[i]}`;html=run(replace,openTag,[clean(html+end),"$1 shadowrootmode=x"]);var cut=run(exec,cutTag,[html]);held="";run(orig,this,[cut?run(slice,html,[0,cut.index]):html]);held=cut?run(slice,html,[cut.index]):"";heldFor=this;};}',
  'function guardHtml(owner,key){var orig=owner[key];lock(owner,key,/^stream/i.test(key)?function(){throw new TypeError("Sandbox streaming HTML blocked");}:function(html,options){html=clean(`${html}`);return run(orig,this,options===undefined?[html]:[html,options]);});}',
  'lock(window,"__goatSandboxFrameGuard",true);watch(document,findDoc);document.addEventListener("DOMContentLoaded",function(){sweep(document,findDoc);});',
  'lock(EP,"attachShadow",attachGuarded);var write=guardWrite(""),writeln=guardWrite("\\n");lock(DP,"write",write);lock(DP,"writeln",writeln);',
  'var types=names(window);for(var i=0;i<types.length;i++){var own=desc(window,types[i]),type=own&&own.value;if(typeof type!=="function"||!type.prototype)continue;var sides=[type,type.prototype];for(var s=0;s<2;s++){var keys=names(sides[s]);for(var k=0;k<keys.length;k++)if(/^(?:set|parse|after|append|before|prepend|replaceWith|stream[A-Za-z]*)HTML(?:Unsafe)?$/.test(keys[k]))guardHtml(sides[s],keys[k]);}}',
  '})();',
];

// After editing, regenerate crates/goat2-host-assets/src/assets/sandbox_lockdown.js and apps/web/public/live-visual-shell.html (byte-exact tests).
export const SANDBOX_EGRESS_LOCKDOWN_SNIPPET = [
  '(function(){"use strict";',
  'var d=Object.getOwnPropertyDescriptor(window,"__goatSandboxEgressLocked");if(d&&d.value===true&&d.configurable===false&&d.writable===false)return;',
  'var def=Object.defineProperty,refApply=Reflect.apply;',
  'function lock(obj,key,val){if(!obj)return;try{delete obj[key];}catch(_e){}try{def(obj,key,{value:val,writable:false,configurable:false,enumerable:false});}catch(_e){}}',
  'lock(window,"__goatSandboxEgressLocked",true);',
  'function isBlockedUrl(raw){var s=String(raw==null?"":raw).replace(/[\\u0000-\\u0020]+/g,"").toLowerCase();return s.indexOf("//")===0||/^(?:https?:|wss?:)/.test(s);}',
  'var blockedGlobals=["RTCPeerConnection","webkitRTCPeerConnection","mozRTCPeerConnection","RTCDataChannel","Worker","SharedWorker","WebSocket","WebSocketStream","WebTransport","EventSource"];',
  'for(var i=0;i<blockedGlobals.length;i++){lock(window,blockedGlobals[i],undefined);}',
  'var frameCtors=["HTMLIFrameElement","HTMLFrameElement","HTMLObjectElement","HTMLEmbedElement"];',
  'for(var f=0;f<frameCtors.length;f++){var fc=window[frameCtors[f]],fp=fc&&fc.prototype;if(!fp)continue;try{def(fp,"contentWindow",{get:function(){return null;},configurable:false,enumerable:false});}catch(_e){}try{def(fp,"contentDocument",{get:function(){return null;},configurable:false,enumerable:false});}catch(_e){}if("getSVGDocument" in fp){lock(fp,"getSVGDocument",function(){return null;});}}',
  'lock(window,"open",function(){return null;});',
  'if(typeof navigator!=="undefined"&&navigator){lock(navigator,"serviceWorker",undefined);lock(navigator,"mediaDevices",undefined);lock(navigator,"sendBeacon",function(){return false;});}',
  'if(typeof window.fetch==="function"){var origFetch=window.fetch;lock(window,"fetch",function(input,init){var u=typeof input==="string"?input:(input&&typeof input==="object"&&"url" in input?input.url:String(input));if(isBlockedUrl(u)){return Promise.reject(new TypeError("Sandbox network egress blocked"));}return refApply(origFetch,this,[input,init]);});}',
  'if(typeof window.XMLHttpRequest==="function"&&window.XMLHttpRequest.prototype&&typeof window.XMLHttpRequest.prototype.open==="function"){var origOpen=window.XMLHttpRequest.prototype.open;lock(window.XMLHttpRequest.prototype,"open",function(method,url){if(isBlockedUrl(url)){throw new TypeError("Sandbox network egress blocked");}return refApply(origOpen,this,arguments);});}',
  '})();',
  ...SANDBOX_FRAME_GUARD_LINES,
].join("");

// Same-length rename matching crates/goat2-host-assets::neutralize_declarative_shadow so the parser creates no unobserved declarative shadow root.
export function neutralizeDeclarativeShadow(html: string): string {
  return html.replace(/(shadowrootmod)e/gi, "$1x");
}

// Closes any unterminated tag (e.g. trailing `<template `) before later document.write calls; inert in normal HTML.
const PAGE_END = "<!--'\">-->";

// Unconditionally injects after leading <!doctype> (never trusts untrusted markers); runtime guard makes re-execution a no-op.
export function injectSandboxEgressLockdown(html: string): string {
  if (typeof html !== "string") {
    return html;
  }
  html = neutralizeDeclarativeShadow(html) + PAGE_END;
  const scriptTag = `<script>${SANDBOX_EGRESS_LOCKDOWN_SNIPPET}</script>`;
  const trimmed = html.replace(/^[\uFEFF \t\r\n]+/, "");
  const lead = html.length - trimmed.length;
  if (trimmed.slice(0, 9).toLowerCase() === "<!doctype") {
    const end = trimmed.indexOf(">");
    if (end !== -1) {
      const at = lead + end + 1;
      return html.slice(0, at) + scriptTag + html.slice(at);
    }
  }
  return scriptTag + html;
}
