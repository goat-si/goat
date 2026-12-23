package si.goat.mobile.features.richcontent.livehtml

/**
 * Second half of the in-page live-visual bootstrap runtime: streaming tabs, tooltips, script
 * execution, height measurement, `applyPatch`, `applyTheme`, link/keyboard handlers, and
 * ResizeObserver. Ported from `apps/mobile/src/features/threads/LiveVisualWebView.tsx:821-1208`.
 */
internal val LIVE_VISUAL_RUNTIME_FEATURES_JS: String = """
function tabTargetId(b){
  return b?(apply(getAttrFn,b,["data-tab-target"])||apply(getAttrFn,b,["aria-controls"])||""):"";
}
function tabTriggers(list){
  return list&&list.querySelectorAll?apply(arraySlice,list.querySelectorAll('[data-tab-target],[role="tab"][aria-controls]'),[]):[];
}
function tabListKey(list,idx){
  var id=list?apply(getAttrFn,list,["id"]):"";
  return id||("tablist-"+idx);
}
function findTabPanel(list,tid){
  if(!tid)return null;
  var scopes=[];
  if(list&&list.parentElement)scopes.push(list.parentElement);
  if(root&&scopes.indexOf(root)===-1)scopes.push(root);
  for(var s=0;s<scopes.length;s++){
    var sc=scopes[s];
    if(!sc||!sc.querySelectorAll)continue;
    var dp=sc.querySelectorAll("[data-tab-panel]");
    for(var i=0;i<dp.length;i++){
      if(apply(getAttrFn,dp[i],["data-tab-panel"])===tid)return dp[i];
    }
    var ap=sc.querySelectorAll('[role="tabpanel"][id]');
    for(var j=0;j<ap.length;j++){
      if(apply(getAttrFn,ap[j],["id"])===tid)return ap[j];
    }
  }
  var el=document.getElementById?document.getElementById(tid):null;
  return el&&(!root||!root.contains||root.contains(el))?el:null;
}
function panelHasContent(p){
  if(!p)return false;
  if(p.childElementCount>0)return true;
  return (gTextContent(p)||"").trim().length>0;
}
function activateTab(list,trigger,notify){
  if(!list||!trigger)return;
  var trs=tabTriggers(list);
  for(var i=0;i<trs.length;i++){
    var b=trs[i],sel=b===trigger;
    apply(setAttrFn,b,["aria-selected",sel?"true":"false"]);
    apply(setAttrFn,b,["tabindex",sel?"0":"-1"]);
    if(b.classList)b.classList.toggle("active",sel);
    var pid=tabTargetId(b),pnl=findTabPanel(list,pid);
    if(pnl){
      pnl.hidden=!sel;
      if(sel&&pnl.style&&pnl.style.display==="none")pnl.style.display="";
      var bid=apply(getAttrFn,b,["id"]);
      if(bid&&!apply(hasAttrFn,pnl,["aria-labelledby"]))apply(setAttrFn,pnl,["aria-labelledby",bid]);
    }
  }
  if(notify!==false)scheduleMeasure();
}
function syncStreamingTabs(isFinal){
  if(!root||!root.querySelectorAll)return;
  var lists=apply(arraySlice,root.querySelectorAll('.nav.nav-pills,[role="tablist"]'),[]);
  var actEl=document.activeElement;
  for(var i=0;i<lists.length;i++){
    var list=lists[i],trs=tabTriggers(list);
    if(trs.length===0)continue;
    var lk=tabListKey(list,i);
    if(!defaultTabs[lk]){
      var def=null;
      for(var d=0;d<trs.length;d++){
        if(apply(getAttrFn,trs[d],["aria-selected"])==="true"||(trs[d].classList&&trs[d].classList.contains("active"))){
          def=trs[d];
          break;
        }
      }
      defaultTabs[lk]=tabTargetId(def||trs[0]);
    }
    var byId=createNull(null),streamTr=null,focusTr=null;
    for(var t=0;t<trs.length;t++){
      var tr=trs[t],tid=tabTargetId(tr);
      if(tid)byId[tid]=tr;
      apply(removeAttrFn,tr,["data-goat-tab-streaming"]);
      var pnl=findTabPanel(list,tid);
      if(!isFinal&&panelHasContent(pnl))streamTr=tr;
      if(pnl&&!pnl.hidden&&actEl&&pnl.contains&&pnl.contains(actEl))focusTr=tr;
    }
    if(!isFinal&&streamTr)apply(setAttrFn,streamTr,["data-goat-tab-streaming","1"]);
    var pinId=userPinnedTabs[lk],pinTr=pinId?byId[pinId]:null,defTr=defaultTabs[lk]?byId[defaultTabs[lk]]:null;
    var chosen=pinTr||focusTr||(!isFinal?(streamTr||defTr||trs[0]):(defTr||trs[0]));
    activateTab(list,chosen,false);
  }
}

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
  if(!isFinal&&rawHtml.length>MAX_BYTES){
    rawHtml=rawHtml.slice(0,MAX_BYTES);
  }
  var safeHtml=trimUnclosedTail(rawHtml,isFinal);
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
})();"""

internal fun buildLiveVisualRuntimeScript(
    encodedSecret: String,
    encodedContrastFallbacks: String,
    maxBytes: Int = WIDGET_STREAM_MAX_BYTES,
): String =
    SANDBOX_EGRESS_LOCKDOWN_SNIPPET +
        buildLiveVisualRuntimeCoreJs(
            encodedSecret = encodedSecret,
            encodedContrastFallbacks = encodedContrastFallbacks,
            maxBytes = maxBytes,
        ) +
        LIVE_VISUAL_RUNTIME_FEATURES_JS
