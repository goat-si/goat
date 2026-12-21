package si.goat.mobile.features.richcontent.livehtml

/**
 * Runtime lockdown snippet injected at the start of sandboxed live-html bootstrap scripts
 * before any author code runs. Ported verbatim from `packages/goat2-client/src/sandboxHardening.ts`.
 */
internal val SANDBOX_EGRESS_LOCKDOWN_SNIPPET: String = listOf(
    """(function(){"use strict";""",
    """var d=Object.getOwnPropertyDescriptor(window,"__goatSandboxEgressLocked");if(d&&d.value===true&&d.configurable===false&&d.writable===false)return;""",
    """var def=Object.defineProperty,refApply=Reflect.apply;""",
    """function lock(obj,key,val){if(!obj)return;try{delete obj[key];}catch(_e){}try{def(obj,key,{value:val,writable:false,configurable:false,enumerable:false});}catch(_e){}}""",
    """lock(window,"__goatSandboxEgressLocked",true);""",
    """function isBlockedUrl(raw){var s=String(raw==null?"":raw).replace(/[\u0000-\u0020]+/g,"").toLowerCase();return s.indexOf("//")===0||/^(?:https?:|wss?:)/.test(s);}""",
    """var blockedGlobals=["RTCPeerConnection","webkitRTCPeerConnection","mozRTCPeerConnection","RTCDataChannel","Worker","SharedWorker","WebSocket","EventSource"];""",
    """for(var i=0;i<blockedGlobals.length;i++){lock(window,blockedGlobals[i],undefined);}""",
    """lock(window,"open",function(){return null;});""",
    """if(typeof navigator!=="undefined"&&navigator){lock(navigator,"serviceWorker",undefined);lock(navigator,"mediaDevices",undefined);lock(navigator,"sendBeacon",function(){return false;});}""",
    """if(typeof window.fetch==="function"){var origFetch=window.fetch;lock(window,"fetch",function(input,init){var u=typeof input==="string"?input:(input&&typeof input==="object"&&"url" in input?input.url:String(input));if(isBlockedUrl(u)){return Promise.reject(new TypeError("Sandbox network egress blocked"));}return refApply(origFetch,this,[input,init]);});}""",
    """if(typeof window.XMLHttpRequest==="function"&&window.XMLHttpRequest.prototype&&typeof window.XMLHttpRequest.prototype.open==="function"){var origOpen=window.XMLHttpRequest.prototype.open;lock(window.XMLHttpRequest.prototype,"open",function(method,url){if(isBlockedUrl(url)){throw new TypeError("Sandbox network egress blocked");}return refApply(origOpen,this,arguments);});}""",
    """})();""",
).joinToString("")

/**
 * First half of the in-page live-visual bootstrap runtime: prototype capture, bridge sealing,
 * visibility pause, error reporting, streaming sanitizer, and DOM diffing.
 * Ported from `apps/mobile/src/features/threads/LiveVisualWebView.tsx:414-820`.
 */
internal fun buildLiveVisualRuntimeCoreJs(
    encodedSecret: String,
    encodedContrastFallbacks: String,
    maxBytes: Int = WIDGET_STREAM_MAX_BYTES,
): String = """(function(){
var secret=$encodedSecret;
var contrastFallbacks=$encodedContrastFallbacks;
var MAX_BYTES=${maxBytes.coerceAtLeast(WIDGET_STREAM_MAX_BYTES)};
var MIN_H=24,MAX_H=20000,SLACK=4;

var apply=Reflect.apply;
var defineProp=Object.defineProperty;
var getDesc=Object.getOwnPropertyDescriptor;
var createNull=Object.create;
var hasOwn=Object.prototype.hasOwnProperty;
var jsonStringify=JSON.stringify;
var arraySlice=Array.prototype.slice;
var rnBridge=window.$LIVE_VISUAL_ANDROID_BRIDGE_NAME||window.ReactNativeWebView;
var rnPost=rnBridge&&typeof rnBridge.postMessage==="function"?rnBridge.postMessage:null;
try{delete window.$LIVE_VISUAL_ANDROID_BRIDGE_NAME;}catch(e){}
try{defineProp(window,"$LIVE_VISUAL_ANDROID_BRIDGE_NAME",{value:undefined,writable:false,configurable:false});}catch(e){}
try{delete window.ReactNativeWebView;}catch(e){}
try{defineProp(window,"ReactNativeWebView",{value:undefined,writable:false,configurable:false});}catch(e){}

var nodeProto=Node.prototype;
var elemProto=Element.prototype;
var attrProto=typeof Attr!=="undefined"?Attr.prototype:null;
var getNodeTypeDesc=getDesc(nodeProto,"nodeType");
var getFirstChildDesc=getDesc(nodeProto,"firstChild");
var getNextSiblingDesc=getDesc(nodeProto,"nextSibling");
var getParentNodeDesc=getDesc(nodeProto,"parentNode");
var getChildNodesDesc=getDesc(nodeProto,"childNodes");
var nodeValueDesc=getDesc(nodeProto,"nodeValue");
var textContentDesc=getDesc(nodeProto,"textContent");
var getTagNameDesc=getDesc(elemProto,"tagName");
var getNSDesc=getDesc(elemProto,"namespaceURI");
var getAttrsDesc=getDesc(elemProto,"attributes");
var getAttrNameDesc=attrProto?getDesc(attrProto,"name"):null;
var getAttrValDesc=attrProto?getDesc(attrProto,"value"):null;
var getAttrNSDesc=attrProto?getDesc(attrProto,"namespaceURI"):null;

var appendChildFn=nodeProto.appendChild;
var replaceChildFn=nodeProto.replaceChild;
var removeChildFn=nodeProto.removeChild;
var getAttrFn=elemProto.getAttribute;
var getAttrNSFn=elemProto.getAttributeNS;
var setAttrFn=elemProto.setAttribute;
var setAttrNSFn=elemProto.setAttributeNS;
var hasAttrFn=elemProto.hasAttribute;
var hasAttrNSFn=elemProto.hasAttributeNS;
var removeAttrFn=elemProto.removeAttribute;
var removeAttrNSFn=elemProto.removeAttributeNS;
var addEventFn=EventTarget.prototype.addEventListener;

function gNodeType(n){return getNodeTypeDesc&&getNodeTypeDesc.get?apply(getNodeTypeDesc.get,n,[]):n.nodeType;}
function gFirstChild(n){return getFirstChildDesc&&getFirstChildDesc.get?apply(getFirstChildDesc.get,n,[]):n.firstChild;}
function gNextSibling(n){return getNextSiblingDesc&&getNextSiblingDesc.get?apply(getNextSiblingDesc.get,n,[]):n.nextSibling;}
function gParentNode(n){return getParentNodeDesc&&getParentNodeDesc.get?apply(getParentNodeDesc.get,n,[]):n.parentNode;}
function gChildNodes(n){var list=getChildNodesDesc&&getChildNodesDesc.get?apply(getChildNodesDesc.get,n,[]):n.childNodes;return apply(arraySlice,list,[]);}
function gNodeValue(n){return nodeValueDesc&&nodeValueDesc.get?apply(nodeValueDesc.get,n,[]):n.nodeValue;}
function sNodeValue(n,v){if(nodeValueDesc&&nodeValueDesc.set){apply(nodeValueDesc.set,n,[v]);}else{n.nodeValue=v;}}
function gTextContent(n){return textContentDesc&&textContentDesc.get?apply(textContentDesc.get,n,[]):n.textContent;}
function gTagName(el){return getTagNameDesc&&getTagNameDesc.get?apply(getTagNameDesc.get,el,[]):el.tagName;}
function gNS(el){return getNSDesc&&getNSDesc.get?apply(getNSDesc.get,el,[]):el.namespaceURI;}
function gAttrs(el){var list=getAttrsDesc&&getAttrsDesc.get?apply(getAttrsDesc.get,el,[]):el.attributes;return list?apply(arraySlice,list,[]):[];}
function gAttrName(a){return getAttrNameDesc&&getAttrNameDesc.get?apply(getAttrNameDesc.get,a,[]):a.name;}
function gAttrVal(a){return getAttrValDesc&&getAttrValDesc.get?apply(getAttrValDesc.get,a,[]):a.value;}
function gAttrNS(a){return getAttrNSDesc&&getAttrNSDesc.get?apply(getAttrNSDesc.get,a,[]):a.namespaceURI;}

var root=document.getElementById("goat-viz-root");
var themeStyle=document.getElementById("goat-viz-theme");
var userPinnedTabs=createNull(null);
var defaultTabs=createNull(null);
var lastSeq=-1,readySent=false,executedFinal=false,lastReportedH=0,lastOverflow="";
var sizeTimes=[],sizeVals=[],frozenUntil=0,vhClamped=false,rafPending=false;
var tooltipEl=null;

var nativeRaf=typeof window.requestAnimationFrame==="function"?window.requestAnimationFrame.bind(window):null;
var nativeCaf=typeof window.cancelAnimationFrame==="function"?window.cancelAnimationFrame.bind(window):null;
var nativeSetInterval=typeof window.setInterval==="function"?window.setInterval.bind(window):null;
var hostVisible=true,docVisible=document.visibilityState!=="hidden",vizPaused=false,rafSeq=1,pausedRafs=[],liveRafs=createNull(null);
function flushPausedRafs(){
  if(vizPaused||pausedRafs.length===0||!nativeRaf)return;
  var batch=pausedRafs.splice(0,pausedRafs.length);
  for(var i=0;i<batch.length;i++){
    (function(en){
      liveRafs[en.id]=nativeRaf(function(ts){
        delete liveRafs[en.id];
        if(vizPaused){pausedRafs.push(en);return;}
        en.cb(ts);
      });
    })(batch[i]);
  }
}
function syncVizPause(){
  var next=!(hostVisible&&docVisible);
  if(next===vizPaused)return;
  vizPaused=next;
  if(vizPaused){apply(setAttrFn,document.documentElement,["data-goat-paused","true"]);}
  else{apply(removeAttrFn,document.documentElement,["data-goat-paused"]);}
  if(!vizPaused)flushPausedRafs();
}
function applyVisibility(v){hostVisible=v!==false;syncVizPause();}
if(nativeRaf&&nativeCaf){
  window.requestAnimationFrame=function(cb){
    if(typeof cb!=="function")return 0;
    var id=++rafSeq,en={id:id,cb:cb};
    if(vizPaused){pausedRafs.push(en);return id;}
    liveRafs[id]=nativeRaf(function(ts){
      delete liveRafs[id];
      if(vizPaused){pausedRafs.push(en);return;}
      cb(ts);
    });
    return id;
  };
  window.cancelAnimationFrame=function(id){
    if(liveRafs[id]!==undefined){nativeCaf(liveRafs[id]);delete liveRafs[id];}
    for(var i=pausedRafs.length-1;i>=0;i--){if(pausedRafs[i].id===id)pausedRafs.splice(i,1);}
  };
}
if(nativeSetInterval){
  window.setInterval=function(fn,ms){
    if(typeof fn!=="function"){
      return apply(nativeSetInterval,window,arguments);
    }
    var args=apply(arraySlice,arguments,[2]);
    return nativeSetInterval(function(){
      if(vizPaused)return;
      fn.apply(window,args);
    },ms);
  };
}
apply(addEventFn,document,["visibilitychange",function(){docVisible=document.visibilityState!=="hidden";syncVizPause();}]);

function post(payload){
  if(!rnPost||!rnBridge)return;
  var out=createNull(null);
  out.secret=secret;
  for(var k in payload){
    if(apply(hasOwn,payload,[k])){
      var v=payload[k];
      if(v!==undefined)out[k]=v;
    }
  }
  try{
    var serialized=apply(jsonStringify,JSON,[out]);
    apply(rnPost,rnBridge,[serialized]);
  }catch(e){}
}

function reportError(kind,msg,line){
  var text=String(msg||"Render error");
  if(text.indexOf("ResizeObserver loop")!==-1)return;
  post({type:"goat/error",kind:kind,message:text.slice(0,500),line:typeof line==="number"?line:undefined});
}

apply(addEventFn,window,["error",function(e){
  reportError("runtime",e&&(e.message||String(e.error||"")),e&&e.lineno);
}]);
apply(addEventFn,window,["unhandledrejection",function(e){
  var r=e&&e.reason;
  reportError("promise",r&&r.message?r.message:String(r||"Unhandled rejection"));
}]);

function extractCompleteCssPrefix(css){
  if(typeof css!=="string"||!css)return "";
  var depth=0,quote="",inComment=false,safeEnd=0;
  for(var i=0;i<css.length;i++){
    var ch=css.charAt(i);
    if(inComment){
      if(ch==="*"&&css.charAt(i+1)==="/"){inComment=false;i++;}
      continue;
    }
    if(quote){
      if(ch==="\\"){i++;continue;}
      if(ch===quote)quote="";
      continue;
    }
    if(ch==="/"&&css.charAt(i+1)==="*"){inComment=true;i++;continue;}
    if(ch==="'"||ch==='"'){quote=ch;continue;}
    if(ch==="{"){depth++;}
    else if(ch==="}"){if(depth>0){depth--;if(depth===0)safeEnd=i+1;}}
    else if(ch===";"&&depth===0){safeEnd=i+1;}
  }
  return safeEnd>0?css.slice(0,safeEnd):"";
}

function trimUnclosedTail(html,isFinal){
  if(isFinal)return html;
  var out=html;
  var lower=out.toLowerCase();
  var scriptOpen=lower.lastIndexOf("<script");
  if(scriptOpen!==-1&&lower.indexOf("</"+"script>",scriptOpen)===-1){
    out=out.slice(0,scriptOpen);
    lower=out.toLowerCase();
  }
  var styleOpen=lower.lastIndexOf("<style");
  if(styleOpen!==-1&&lower.indexOf("</"+"style>",styleOpen)===-1){
    var styleGt=out.indexOf(">",styleOpen);
    if(styleGt===-1){
      out=out.slice(0,styleOpen);
    }else{
      var completeCss=extractCompleteCssPrefix(out.slice(styleGt+1));
      out=completeCss?out.slice(0,styleOpen)+"<style>"+completeCss+"</"+"style>":out.slice(0,styleOpen);
    }
    lower=out.toLowerCase();
  }
  var commentOpen=out.lastIndexOf("<!--");
  if(commentOpen!==-1&&out.indexOf("-->",commentOpen+4)===-1){
    out=out.slice(0,commentOpen);
  }
  var lastLt=out.lastIndexOf("<");
  var lastGt=out.lastIndexOf(">");
  if(lastLt>lastGt){
    out=out.slice(0,lastLt);
  }
  return out;
}

var URL_ATTRS={href:1,src:1,action:1,formaction:1,"xlink:href":1};
var FORBIDDEN_TAGS={BASE:1,LINK:1,IFRAME:1,OBJECT:1,EMBED:1};

function normalizeUrlScheme(val){
  return String(val||"").replace(/[\u0000-\u0020]+/g,"").toLowerCase();
}

function isDangerousUrl(attrName,val,isFinal){
  var norm=normalizeUrlScheme(val);
  if(/^(?:javascript|vbscript):/i.test(norm))return true;
  if(/^data:/i.test(norm)){
    if(!isFinal)return true;
    if((attrName==="src"||attrName==="xlink:href")&&/^data:image\/(?:png|jpeg|jpg|gif|webp|avif|bmp|x-icon);/i.test(norm))return false;
    return true;
  }
  return false;
}

function isDeclarativeTab(el){
  if(!el)return false;
  if(apply(hasAttrFn,el,["data-tab-target"]))return true;
  return apply(getAttrFn,el,["role"])==="tab"&&apply(hasAttrFn,el,["aria-controls"]);
}

function fixMutedTextCss(css){
  return css.replace(/(^|[{;\s])color\s*:\s*var\(\s*--muted\s*(?:,[^()]*(?:\([^()]*\)[^()]*)*)?\)/gi,"${'$'}1color:var(--muted-foreground)");
}

function sanitizeStyleText(css){
  if(typeof css!=="string"||!css)return "";
  var out=fixMutedTextCss(css.replace(/@charset\b[^;]*(?:;|$)/gi,"").replace(/@import\b[^;]*(?:;|$)/gi,"").replace(/url\s*\(\s*(['"]?)\s*(?:(?:https?:)?\/\/|javascript:|vbscript:)[^)]*\1\s*\)/gi,"none")).trim();
  return out?"@layer goat-user{"+out+"}":"";
}

function sanitizeAndCollectScripts(node,isFinal,scriptsOut){
  var child=gFirstChild(node);
  while(child){
    var next=gNextSibling(child);
    if(gNodeType(child)===1){
      var tag=String(gTagName(child)||"").toUpperCase();
      if(tag==="SCRIPT"){
        scriptsOut.push(child);
        var p=gParentNode(child);
        if(p)apply(removeChildFn,p,[child]);
        child=next;
        continue;
      }
      if(tag==="STYLE"){
        child.textContent=sanitizeStyleText(gTextContent(child)||"");
        child=next;
        continue;
      }
      if(FORBIDDEN_TAGS[tag]||(tag==="META"&&apply(hasAttrFn,child,["http-equiv"]))){
        var fp=gParentNode(child);
        if(fp)apply(removeChildFn,fp,[child]);
        child=next;
        continue;
      }
      var attrs=gAttrs(child);
      for(var i=attrs.length-1;i>=0;i--){
        var a=attrs[i];
        var aName=gAttrName(a);
        var aLower=String(aName||"").toLowerCase();
        var aVal=gAttrVal(a);
        var aNS=gAttrNS(a);
        var removeIt=false;
        if(aLower==="srcdoc"){
          removeIt=true;
        }else if(!isFinal&&aLower.indexOf("on")===0){
          removeIt=true;
        }else if(URL_ATTRS[aLower]&&isDangerousUrl(aLower,aVal,isFinal)){
          removeIt=true;
        }
        if(removeIt){
          if(aNS){apply(removeAttrNSFn,child,[aNS,aName.indexOf(":")!==-1?aName.split(":")[1]:aName]);}
          else{apply(removeAttrFn,child,[aName]);}
        }else if(aLower==="style"&&/var\(\s*--muted\b/i.test(aVal||"")){
          var fixedStyle=fixMutedTextCss(aVal||"");
          if(fixedStyle!==aVal){apply(setAttrFn,child,[aName,fixedStyle]);}
        }else if(aLower==="fill"&&(tag==="TEXT"||tag==="TSPAN")&&/^\s*var\(\s*--muted\s*(?:,[^)]*)?\)\s*$/i.test(aVal||"")){
          apply(setAttrFn,child,[aName,"var(--muted-foreground)"]);
        }
      }
      if(!isFinal){
        if(tag==="BUTTON"||tag==="INPUT"||tag==="SELECT"||tag==="TEXTAREA"){
          if(!isDeclarativeTab(child)){
            apply(setAttrFn,child,["disabled","disabled"]);
          }
        }else if(tag==="A"){
          apply(setAttrFn,child,["aria-disabled","true"]);
        }
        if(apply(hasAttrFn,child,["contenteditable"])){
          apply(setAttrFn,child,["contenteditable","false"]);
        }
      }
      sanitizeAndCollectScripts(child,isFinal,scriptsOut);
    }
    child=next;
  }
}

function syncElementAttrs(target,source){
  var tAttrs=gAttrs(target);
  for(var i=tAttrs.length-1;i>=0;i--){
    var ta=tAttrs[i];
    var tName=gAttrName(ta);
    var tNS=gAttrNS(ta);
    if(tName==="data-goat-stream-enter"||tName==="data-goat-executed")continue;
    var localName=tNS&&tName.indexOf(":")!==-1?tName.split(":")[1]:tName;
    var exists=tNS?apply(hasAttrNSFn,source,[tNS,localName]):apply(hasAttrFn,source,[tName]);
    if(!exists){
      if(tNS){apply(removeAttrNSFn,target,[tNS,localName]);}
      else{apply(removeAttrFn,target,[tName]);}
    }
  }
  var sAttrs=gAttrs(source);
  for(var j=0;j<sAttrs.length;j++){
    var sa=sAttrs[j];
    var sName=gAttrName(sa);
    var sVal=gAttrVal(sa);
    var sNS=gAttrNS(sa);
    if(sNS){
      var sLocal=sName.indexOf(":")!==-1?sName.split(":")[1]:sName;
      if(apply(getAttrNSFn,target,[sNS,sLocal])!==sVal){
        apply(setAttrNSFn,target,[sNS,sName,sVal]);
      }
    }else if(apply(getAttrFn,target,[sName])!==sVal){
      apply(setAttrFn,target,[sName,sVal]);
    }
  }
}

function synchronizeChildren(target,source,isFinal){
  var sNodes=gChildNodes(source);
  var tNodes=gChildNodes(target);
  for(var i=0;i<sNodes.length;i++){
    var incoming=sNodes[i];
    var existing=tNodes[i];
    if(!existing){
      if(!isFinal&&gNodeType(incoming)===1){
        var incTag=String(gTagName(incoming)||"").toUpperCase();
        if(incTag!=="STYLE"&&incTag!=="SCRIPT"&&incTag!=="TEMPLATE"){
          apply(setAttrFn,incoming,["data-goat-stream-enter","1"]);
          apply(addEventFn,incoming,["animationend",function(){apply(removeAttrFn,this,["data-goat-stream-enter"]);},{once:true}]);
        }
      }
      apply(appendChildFn,target,[incoming]);
    }else if(gNodeType(existing)===gNodeType(incoming)){
      var nt=gNodeType(existing);
      if(nt===3||nt===8){
        if(gNodeValue(existing)!==gNodeValue(incoming))sNodeValue(existing,gNodeValue(incoming));
      }else if(nt===1&&gTagName(existing)===gTagName(incoming)&&gNS(existing)===gNS(incoming)){
        syncElementAttrs(existing,incoming);
        synchronizeChildren(existing,incoming,isFinal);
      }else{
        apply(replaceChildFn,target,[incoming,existing]);
      }
    }else{
      apply(replaceChildFn,target,[incoming,existing]);
    }
  }
  if(isFinal){
    var currentNodes=gChildNodes(target);
    for(var k=currentNodes.length-1;k>=sNodes.length;k--){
      apply(removeChildFn,target,[currentNodes[k]]);
    }
  }
}
"""
