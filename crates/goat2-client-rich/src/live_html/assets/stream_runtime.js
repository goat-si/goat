var own=document.currentScript;if(own&&own.parentNode)own.parentNode.removeChild(own);
var contrastFallbacks={light:{mutedForeground:"#555e6b",foreground:"#15171b"},dark:{mutedForeground:"#9ba3b3",foreground:"#f1f2f5"}};
var MIN_H=24,MAX_H=20000,SLACK=4;
var apply=Reflect.apply;
var defineProp=Object.defineProperty;
var getDesc=Object.getOwnPropertyDescriptor;
var createNull=Object.create;
var hasOwn=Object.prototype.hasOwnProperty;
var jsonStringify=JSON.stringify;
var arraySlice=Array.prototype.slice;
var hostBridge=window.GoatLiveVisualBridge;
var hostPost=hostBridge&&typeof hostBridge.postMessage==="function"?hostBridge.postMessage:null;
try{delete window.GoatLiveVisualBridge;}catch(e){}
try{defineProp(window,"GoatLiveVisualBridge",{value:undefined,writable:false,configurable:false});}catch(e){}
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
var themeStyle=document.getElementById("goat-theme");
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
  if(!hostPost||!hostBridge)return;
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
    apply(hostPost,hostBridge,[serialized]);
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
function initTooltips(){
  if(tooltipEl)return;
  tooltipEl=document.createElement("div");
  tooltipEl.style.cssText="position:fixed;z-index:9999;pointer-events:none;display:none;max-width:240px;padding:6px 10px;border-radius:8px;font-size:12px;background:var(--popover,var(--card));color:var(--popover-foreground,var(--foreground));border:1px solid var(--border)";
  apply(appendChildFn,document.body,[tooltipEl]);
  apply(addEventFn,root,["click",function(e){
    var el=e.target&&e.target.closest?e.target.closest("[data-tooltip]"):null;
    if(!el){tooltipEl.style.display="none";return;}
    var text=apply(getAttrFn,el,["data-tooltip"]);
    if(!text)return;
    tooltipEl.textContent=text;
    tooltipEl.style.display="block";
    var r=el.getBoundingClientRect();
    var left=Math.max(8,Math.min(window.innerWidth-248,r.left));
    var top=Math.max(8,r.top-36);
    tooltipEl.style.left=left+"px";
    tooltipEl.style.top=top+"px";
  }]);
}
function runPendingScripts(scripts){
  if(executedFinal)return;
  executedFinal=true;
  for(var i=0;i<scripts.length;i++){
    var src=scripts[i];
    if(apply(getAttrFn,src,["data-goat-executed"])==="1")continue;
    var attrs=gAttrs(src),kept=[],hasSrc=false;
    for(var j=0;j<attrs.length;j++){
      var a=attrs[j],aName=gAttrName(a),aVal=gAttrVal(a);
      if(String(aName||"").toLowerCase()==="src"){hasSrc=true;}
      else{kept.push({name:aName,value:aVal});}
    }
    var codeText=gTextContent(src)||"";
    if(hasSrc&&codeText.trim().length===0)continue;
    var el=document.createElement("script");
    apply(setAttrFn,el,["data-goat-executed","1"]);
    for(var k=0;k<kept.length;k++){
      apply(setAttrFn,el,[kept[k].name,kept[k].value]);
    }
    el.textContent=codeText;
    try{
      apply(appendChildFn,root,[el]);
    }catch(err){
      reportError("script",err&&err.message?err.message:String(err));
    }
  }
  scheduleMeasure();
}
function checkOverflow(){
  var d=document.documentElement,b=document.body;
  var x=Math.max(d.scrollWidth,b?b.scrollWidth:0,root?root.scrollWidth:0)>window.innerWidth+1;
  var y=Math.max(d.scrollHeight,b?b.scrollHeight:0)>window.innerHeight+1;
  var key=x+","+y;
  if(key===lastOverflow)return;
  lastOverflow=key;
  post({type:"goat/overflow",x:x,y:y});
}
function measureContentHeight(){
  if(!root)return 0;
  var h=Math.ceil(Math.max(root.scrollHeight,root.getBoundingClientRect().height));
  if(window.innerHeight>0&&Math.abs(h-window.innerHeight)<=1&&!vhClamped){
    vhClamped=true;
    var prev=root.style.minHeight;
    root.style.minHeight="0px";
    var clamped=Math.ceil(root.getBoundingClientRect().height);
    root.style.minHeight=prev;
    if(clamped>0&&clamped<h)h=clamped;
    vhClamped=false;
  }
  return Math.max(MIN_H,Math.min(MAX_H,h));
}
function hasVisibleContent(node){
  if(!node)return false;
  var kids=gChildNodes(node);
  for(var i=0;i<kids.length;i++){
    var c=kids[i],nt=gNodeType(c);
    if(nt===3&&String(gNodeValue(c)||"").trim().length>0)return true;
    if(nt===1){
      var tg=String(gTagName(c)||"").toUpperCase();
      if(tg==="STYLE"||tg==="SCRIPT"||tg==="TEMPLATE"||tg==="LINK"||tg==="META")continue;
      if(c.hidden||apply(hasAttrFn,c,["hidden"]))continue;
      if(tg==="SVG"||tg==="CANVAS"||tg==="IMG"||tg==="VIDEO"||tg==="HR"||tg==="INPUT"||tg==="BUTTON")return true;
      if(hasVisibleContent(c))return true;
    }
  }
  return false;
}
function hasVisibleElement(node){
  if(!node)return false;
  var kids=gChildNodes(node);
  for(var i=0;i<kids.length;i++){
    var c=kids[i];
    if(gNodeType(c)!==1)continue;
    var tg=String(gTagName(c)||"").toUpperCase();
    if(tg==="STYLE"||tg==="SCRIPT"||tg==="TEMPLATE"||tg==="LINK"||tg==="META")continue;
    if(c.hidden||apply(hasAttrFn,c,["hidden"]))continue;
    return true;
  }
  return false;
}
function measureAndReport(isFinal){
  checkOverflow();
  var now=Date.now();
  if(!isFinal&&now<frozenUntil)return;
  var h=measureContentHeight();
  var vis=hasVisibleContent(root)||(hasVisibleElement(root)&&h>=32);
  if(!readySent&&vis){
    readySent=true;
    post({type:"goat/ready",height:h});
  }
  if(!isFinal&&Math.abs(h-lastReportedH)<SLACK)return;
  sizeTimes.push(now);
  sizeVals.push(h);
  while(sizeTimes.length>0&&now-sizeTimes[0]>2000){
    sizeTimes.shift();
    sizeVals.shift();
  }
  if(!isFinal&&sizeTimes.length>40){
    var uniq=createNull(null);
    var count=0;
    for(var i=0;i<sizeVals.length;i++){
      if(!uniq[sizeVals[i]]){uniq[sizeVals[i]]=1;count++;}
    }
    if(count<=8){
      frozenUntil=now+2000;
      return;
    }
  }
  lastReportedH=h;
  post({type:"goat/size",height:h,isFinal:!!isFinal});
}
function scheduleMeasure(){
  if(rafPending)return;
  rafPending=true;
  var raf=nativeRaf||function(cb){return setTimeout(cb,16);};
  raf(function(){
    rafPending=false;
    measureAndReport(false);
  });
}
function applyPatch(payload){
  if(!payload||typeof payload!=="object"||!root)return;
  if(document.documentElement)apply(setAttrFn,document.documentElement,["data-goat-live-visual","1"]);
  var seq=typeof payload.seq==="number"?payload.seq:lastSeq+1;
  if(seq<=lastSeq)return;
  lastSeq=seq;
  var isFinal=payload.isFinal===true;
  var rawHtml=typeof payload.html==="string"?payload.html:"";
  var safeHtml=isFinal?rawHtml:trimOpenStyle(rawHtml);
  var tpl=document.createElement("template");
  tpl.innerHTML=safeHtml;
  var scripts=[];
  sanitizeAndCollectScripts(tpl.content,isFinal,scripts);
  var blockedSrcs=[],blockedSeen=createNull(null);
  for(var bs=0;bs<scripts.length;bs++){
    var rawSrc=apply(getAttrFn,scripts[bs],["src"]);
    if(rawSrc!==null){
      var sl=String(rawSrc||"").trim()||"(external)";
      if(!blockedSeen[sl]){blockedSeen[sl]=true;blockedSrcs.push(sl);}
    }
  }
  if(blockedSrcs.length>0){
    var refEl=document.createElement("div");
    apply(setAttrFn,refEl,["data-goat-script-refusal","1"]);
    apply(setAttrFn,refEl,["class","callout callout-warn"]);
    apply(setAttrFn,refEl,["role","status"]);
    refEl.textContent="External script blocked in offline mode: "+blockedSrcs.join(", ");
    var firstTpl=gFirstChild(tpl.content);
    if(firstTpl&&tpl.content.insertBefore)tpl.content.insertBefore(refEl,firstTpl);
    else apply(appendChildFn,tpl.content,[refEl]);
  }
  synchronizeChildren(root,tpl.content,isFinal);
  syncStreamingTabs(isFinal);
  var emitFinal=isFinal&&!executedFinal;
  if(isFinal){
    if(typeof payload.runtimeJs==="string"&&payload.runtimeJs.length>0&&!window.__goatChartRuntimeLoaded){
      window.__goatChartRuntimeLoaded=true;
      var rtEl=document.createElement("script");
      apply(setAttrFn,rtEl,["id","goat-viz-chart-runtime"]);
      apply(setAttrFn,rtEl,["data-goat-executed","1"]);
      rtEl.textContent=payload.runtimeJs;
      try{
        apply(appendChildFn,document.head||root,[rtEl]);
      }catch(rtErr){
        reportError("script",rtErr&&rtErr.message?rtErr.message:String(rtErr));
      }
    }
    runPendingScripts(scripts);
    initTooltips();
  }
  measureAndReport(emitFinal);
}
function parseCssRgb(c){
  if(typeof c!=="string")return null;
  var s=c.trim();
  if(s.charAt(0)==="#"){
    var h=s.slice(1);
    if(h.length===3)h=h[0]+h[0]+h[1]+h[1]+h[2]+h[2];
    if(/^[0-9a-f]{6}$/i.test(h))return [parseInt(h.slice(0,2),16),parseInt(h.slice(2,4),16),parseInt(h.slice(4,6),16)];
    return null;
  }
  var m=/^rgba?\(\s*([0-9.]+)\s*[,\s]\s*([0-9.]+)\s*[,\s]\s*([0-9.]+)/i.exec(s);
  return m?[Number(m[1]),Number(m[2]),Number(m[3])]:null;
}
function relLum(rgb){
  var out=0,w=[0.2126,0.7152,0.0722];
  for(var i=0;i<3;i++){var n=Math.max(0,Math.min(255,rgb[i]))/255;out+=w[i]*(n<=0.03928?n/12.92:Math.pow((n+0.055)/1.055,2.4));}
  return out;
}
function contrastRatio(a,b){var la=relLum(a),lb=relLum(b);return (Math.max(la,lb)+0.05)/(Math.min(la,lb)+0.05);}
function applyTheme(theme){
  if(!theme||typeof theme!=="object"||!theme.tokens||typeof theme.tokens!=="object")return;
  var mode=theme.mode==="light"?"light":"dark";
  document.documentElement.classList.toggle("dark",mode==="dark");
  document.documentElement.classList.toggle("light",mode==="light");
  apply(setAttrFn,document.documentElement,["data-theme",mode]);
  if(theme.highContrast){apply(setAttrFn,document.documentElement,["data-high-contrast","true"]);}
  else{apply(removeAttrFn,document.documentElement,["data-high-contrast"]);}
  if(theme.reducedMotion){apply(setAttrFn,document.documentElement,["data-reduced-motion","true"]);}
  else{apply(removeAttrFn,document.documentElement,["data-reduced-motion"]);}
  var tokens=createNull(null);
  for(var k in theme.tokens){
    if(apply(hasOwn,theme.tokens,[k])&&/^--[a-z0-9-]+$/.test(k)){
      tokens[k]=String(theme.tokens[k]).replace(/[;{}<>]/g,"");
    }
  }
  var bgRgb=parseCssRgb(tokens["--card"])||parseCssRgb(tokens["--background"])||(mode==="light"?[255,255,255]:[24,24,24]);
  var mfRgb=parseCssRgb(tokens["--muted-foreground"]);
  if(!tokens["--muted-foreground"]||(mfRgb&&contrastRatio(mfRgb,bgRgb)<4.5)){
    tokens["--muted-foreground"]=contrastFallbacks[mode].mutedForeground;
  }
  if(!tokens["--card-foreground"]){
    tokens["--card-foreground"]=tokens["--foreground"]||contrastFallbacks[mode].foreground;
  }
  var css=":root{color-scheme:"+mode+";";
  for(var tk in tokens){
    if(apply(hasOwn,tokens,[tk])){
      css+=tk+":"+tokens[tk]+";";
    }
  }
  css+="}";
  if(themeStyle)themeStyle.textContent=css;
  try{
    window.dispatchEvent(new CustomEvent("themechange",{detail:theme}));
  }catch(e){}
}
defineProp(window,"__goatVizPatch",{value:applyPatch,writable:false,configurable:false,enumerable:false});
defineProp(window,"__goatVizApplyTheme",{value:applyTheme,writable:false,configurable:false,enumerable:false});
defineProp(window,"__goatVizVisibility",{value:applyVisibility,writable:false,configurable:false,enumerable:false});
apply(addEventFn,document,["click",function(e){
  var tab=e.target&&e.target.closest?e.target.closest('.nav.nav-pills [data-tab-target],[role="tablist"] [role="tab"][aria-controls],[data-tab-target]'):null;
  if(tab){
    var list=tab.closest?tab.closest('.nav.nav-pills,[role="tablist"]'):null;
    if(list&&root){
      var allLists=apply(arraySlice,root.querySelectorAll('.nav.nav-pills,[role="tablist"]'),[]);
      var lIdx=allLists.indexOf(list);
      var lk=tabListKey(list,lIdx<0?0:lIdx);
      var tid=tabTargetId(tab);
      if(tid)userPinnedTabs[lk]=tid;
      activateTab(list,tab,true);
    }
    return;
  }
  var a=e.target&&e.target.closest?e.target.closest("a[href]"):null;
  if(!a)return;
  var href=apply(getAttrFn,a,["href"])||"";
  if(href.charAt(0)==="#"){
    e.preventDefault();
    var targetId=href.slice(1);
    var target=targetId?document.getElementById(targetId):null;
    if(target&&typeof target.scrollIntoView==="function"){
      target.scrollIntoView({behavior:"smooth",block:"nearest"});
    }
    return;
  }
  e.preventDefault();
  if(e.isTrusted&&/^https?:\/\//i.test(href)){
    post({type:"goat/open-link",href:href});
  }
},true]);
apply(addEventFn,document,["keydown",function(e){
  var tab=e.target&&e.target.closest?e.target.closest('.nav.nav-pills [data-tab-target],[role="tablist"] [role="tab"][aria-controls]'):null;
  if(!tab)return;
  var list=tab.closest?tab.closest('.nav.nav-pills,[role="tablist"]'):null;
  if(!list||!root)return;
  var trs=tabTriggers(list),idx=trs.indexOf(tab);
  if(idx===-1)return;
  var nextIdx=-1;
  if(e.key==="ArrowRight")nextIdx=(idx+1)%trs.length;
  else if(e.key==="ArrowLeft")nextIdx=(idx-1+trs.length)%trs.length;
  else if(e.key==="Home")nextIdx=0;
  else if(e.key==="End")nextIdx=trs.length-1;
  else if(e.key==="Enter"||e.key===" ")nextIdx=idx;
  if(nextIdx===-1)return;
  e.preventDefault();
  var nextTab=trs[nextIdx];
  var allLists=apply(arraySlice,root.querySelectorAll('.nav.nav-pills,[role="tablist"]'),[]);
  var lIdx=allLists.indexOf(list),lk=tabListKey(list,lIdx<0?0:lIdx),tid=tabTargetId(nextTab);
  if(tid)userPinnedTabs[lk]=tid;
  activateTab(list,nextTab,true);
  if(nextTab!==tab&&nextTab.focus)nextTab.focus();
},true]);
if(window.ResizeObserver&&root){
  var ro=new ResizeObserver(scheduleMeasure);
  ro.observe(root);
}
