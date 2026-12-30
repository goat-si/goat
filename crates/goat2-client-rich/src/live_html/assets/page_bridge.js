(function(secret){"use strict";
var own=document.currentScript;if(own&&own.parentNode)own.parentNode.removeChild(own);
var name="GoatLiveVisualBridge",bridge=window[name];
var postFn=bridge&&typeof bridge.postMessage==="function"?bridge.postMessage:null;
try{delete window[name];}catch(_e){}
try{Object.defineProperty(window,name,{value:undefined,writable:false,configurable:false});}catch(_e){}
var apply=Reflect.apply,create=Object.create,stringify=JSON.stringify,decode=decodeURIComponent,later=window.setTimeout;
var listen=EventTarget.prototype.addEventListener,attr=Element.prototype.getAttribute,closest=Element.prototype.closest;
var prevent=Event.prototype.preventDefault,byId=Document.prototype.getElementById,reveal=Element.prototype.scrollIntoView;
function send(type,key,value,kind,line){
  if(!postFn)return;
  var out=create(null);out.secret=secret;out.type=type;out[key]=value;
  if(kind!==undefined)out.kind=kind;
  if(typeof line==="number")out.line=line;
  try{apply(postFn,bridge,[stringify(out)]);}catch(_e){}
}
function fail(kind,message,line){
  var text=String(message||"Render error");
  if(text.indexOf("ResizeObserver loop")!==-1)return;
  send("goat/error","message",text.slice(0,500),kind,line);
}
apply(listen,window,["error",function(e){if(e&&(e.message||e.error))fail("runtime",e.message||e.error,e.lineno);}]);
apply(listen,window,["unhandledrejection",function(e){var r=e&&e.reason;fail("promise",r&&r.message?r.message:r||"Unhandled rejection");}]);
apply(listen,document,["securitypolicyviolation",function(e){
  if(/^script-src/.test(e.effectiveDirective)&&/^https?:/i.test(e.blockedURI))fail("script","External script blocked in offline mode: "+e.blockedURI);
}]);
apply(listen,document,["DOMContentLoaded",function(){send("goat/ready","height",0);}]);
function anchorTarget(id){
  var found=apply(byId,document,[id]);
  if(!found){try{found=apply(byId,document,[decode(id)]);}catch(_e){}}
  return found;
}
apply(listen,window,["click",function(e){
  if(e.defaultPrevented)return;
  var from=e.target&&e.target.nodeType===1?e.target:e.target&&e.target.parentElement;
  var link=from?apply(closest,from,["a[href],area[href]"]):null;
  if(!link)return;
  var href=String(apply(attr,link,["href"])||"").trim();
  if(href.charAt(0)==="#"){
    var before=location.href,id=href.slice(1);
    apply(later,window,[function(){
      if(e.defaultPrevented||location.href!==before)return;
      var to=id?anchorTarget(id):null;
      if(to)apply(reveal,to,[]);
      else if(id===""||id.toLowerCase()==="top")window.scrollTo(0,0);
    },0]);
    return;
  }
  apply(prevent,e,[]);
  if(e.isTrusted&&/^https?:\/\//i.test(href)){
    send("goat/open-link","href",href);
  }
}]);
})
