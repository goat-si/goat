(function(secret,relayAppMessages){"use strict";
var handlers=window.webkit&&window.webkit.messageHandlers?window.webkit.messageHandlers:null;
var heightHandler=handlers&&handlers.goatHeight?handlers.goatHeight:null;
var readyHandler=handlers&&handlers.goatVisualReady?handlers.goatVisualReady:null;
var linkHandler=handlers&&handlers.goatOpenLink?handlers.goatOpenLink:null;
var errorHandler=handlers&&handlers.goatVisualError?handlers.goatVisualError:null;
function isWebLink(href){return /^https:\/\/[^\s\/?#@]+(?:[\/?#]|$)/i.test(href)&&!/[\u0000-\u001f\u007f]/.test(href);}
function reportError(msg){
  var text=String(msg||"Render error");
  if(text.indexOf("ResizeObserver loop")!==-1)return;
  if(errorHandler){try{errorHandler.postMessage({secret:secret,message:text.slice(0,500)});}catch(_e){}}
}
if(!window.__goatErrorsHooked){
  window.__goatErrorsHooked=true;
  window.addEventListener("error",function(e){reportError(e&&(e.message||String(e.error||"")));});
  window.addEventListener("unhandledrejection",function(e){var r=e&&e.reason;reportError(r&&r.message?r.message:String(r||"Unhandled rejection"));});
}
window.addEventListener("message",function(ev){
  if(ev.source!==window)return;
  var d=ev.data;
  if(!d||typeof d!=="object"||d.__goatBridge!==true)return;
  if(d.type==="goat/open-link"&&typeof d.href==="string"&&isWebLink(d.href)){
    if(linkHandler){try{linkHandler.postMessage({secret:secret,href:d.href});}catch(_e){}}
  }else if(d.type==="goat/send-prompt"&&typeof d.prompt==="string"){
    var pHandler=handlers&&handlers.goatMcpBridge?handlers.goatMcpBridge:null;
    if(pHandler){try{pHandler.postMessage({secret:secret,message:{jsonrpc:"2.0",method:"goat/send-prompt",params:{prompt:d.prompt.slice(0,4000)}}});}catch(_e){}}
  }else if(d.type==="goat/error"&&typeof d.message==="string"){
    reportError(d.message);
  }
});
var appHandler=relayAppMessages&&handlers&&handlers.goatMcpBridge?handlers.goatMcpBridge:null;
if(appHandler){
  window.addEventListener("message",function(ev){
    if(ev.source!==window)return;
    var d=ev.data;
    if(!d||typeof d!=="object"||d.jsonrpc!=="2.0"||typeof d.method!=="string")return;
    try{appHandler.postMessage({secret:secret,message:d});}catch(_e){}
  });
}
var lastH=0,rafId=0;
function measureHeight(){
  var root=document.getElementById("goat-viz-root")||document.body;
  if(!root)return 0;
  var rect=root.getBoundingClientRect();
  return Math.ceil(Math.max(root.scrollHeight||0,Math.ceil(rect.height||0)));
}
function reportHeight(){
  var h=measureHeight();
  if(h>0&&Math.abs(h-lastH)>=2){
    lastH=h;
    if(heightHandler){try{heightHandler.postMessage({secret:secret,height:h});}catch(_e){}}
  }
}
function scheduleMeasure(){
  if(rafId)return;
  rafId=window.requestAnimationFrame(function(){rafId=0;reportHeight();});
}
document.addEventListener("click",function(ev){
  if(!ev.isTrusted)return;
  var anchor=ev.target&&ev.target.closest?ev.target.closest("a[href]"):null;
  if(!anchor)return;
  var href=anchor.getAttribute("href")||"";
  if(href.charAt(0)==="#")return;
  ev.preventDefault();
  if(isWebLink(href)&&linkHandler){try{linkHandler.postMessage({secret:secret,href:href});}catch(_e){}}
},true);
function finishReveal(){
  reportHeight();
  window.requestAnimationFrame(function(){
    window.requestAnimationFrame(function(){
      reportHeight();
      if(readyHandler){try{readyHandler.postMessage({secret:secret,ready:true});}catch(_e){}}
    });
  });
}
if(document.readyState==="complete"){finishReveal();}else{window.addEventListener("load",finishReveal);}
if(typeof ResizeObserver!=="undefined"){
  var ro=new ResizeObserver(scheduleMeasure);
  var r=document.getElementById("goat-viz-root")||document.body;
  if(r)ro.observe(r);
  scheduleMeasure();
}
if(typeof MutationObserver!=="undefined"){
  var mo=new MutationObserver(scheduleMeasure);
  var mr=document.getElementById("goat-viz-root")||document.body;
  if(mr)mo.observe(mr,{childList:true,subtree:true,attributes:true});
}
})
