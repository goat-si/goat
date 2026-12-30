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
function trimOpenStyle(html){
  var lower=html.toLowerCase();
  var styleOpen=lower.lastIndexOf("<style");
  if(styleOpen===-1||lower.indexOf("</"+"style>",styleOpen)!==-1)return html;
  var styleGt=html.indexOf(">",styleOpen);
  var completeCss=styleGt===-1?"":extractCompleteCssPrefix(html.slice(styleGt+1));
  return html.slice(0,styleOpen)+(completeCss?"<style>"+completeCss+"</"+"style>":"");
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
  return css.replace(/(^|[{;\s])color\s*:\s*var\(\s*--muted\s*(?:,[^()]*(?:\([^()]*\)[^()]*)*)?\)/gi,"$1color:var(--muted-foreground)");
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
