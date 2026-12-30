(function(fallbackTheme){"use strict";
var widgetState=null;
function readDomTheme(){
  var root=document.documentElement;
  if(!root)return fallbackTheme;
  var attr=root.getAttribute("data-theme");
  if(attr==="dark"||attr==="light")return attr;
  if(root.classList&&root.classList.contains("dark"))return "dark";
  if(root.classList&&root.classList.contains("light"))return "light";
  return fallbackTheme;
}
function post(type,extra){
  var payload={__goatBridge:true,type:type};
  if(extra&&typeof extra==="object"){
    var ks=Object.keys(extra);
    for(var i=0;i<ks.length;i++){payload[ks[i]]=extra[ks[i]];}
  }
  try{window.postMessage(payload,"*");}catch(_e){}
}
var goatApi={
  get theme(){return readDomTheme();},
  sendPrompt:function(prompt){
    var text=String(prompt==null?"":prompt).trim();
    if(!text)return false;
    post("goat/send-prompt",{prompt:text.slice(0,4000)});
    return true;
  },
  openLink:function(href){
    var url=String(href==null?"":href).trim();
    if(!/^https:\/\//i.test(url))return false;
    post("goat/open-link",{href:url});
    return true;
  },
  setState:function(next){
    widgetState=next;
    post("goat/state-write",{state:next});
  },
  getState:function(){return widgetState;},
  reportError:function(msg){post("goat/error",{message:String(msg||"Render error").slice(0,500)});}
};
try{Object.defineProperty(window,"goat",{value:Object.freeze(goatApi),writable:false,configurable:false,enumerable:true});}catch(_e){window.goat=goatApi;}
document.addEventListener("click",function(ev){
  var b=ev.target&&ev.target.closest?ev.target.closest("[data-tab-target]"):null;
  if(!b)return;
  var root=document.getElementById("goat-viz-root")||document.body;
  var tid=b.getAttribute("data-tab-target");
  var grp=b.closest(".nav,.viz-tabs")||root;
  var sibs=grp.querySelectorAll("[data-tab-target]");
  for(var s=0;s<sibs.length;s++){
    var sb=sibs[s],sel=sb===b;
    sb.setAttribute("aria-selected",sel?"true":"false");
    sb.classList.toggle("active",sel);
    var pid=sb.getAttribute("data-tab-target"),p=pid?root.querySelector('[data-tab-panel="'+pid+'"]'):null;
    if(p)p.hidden=!sel;
  }
  if(tid){var ap=root.querySelector('[data-tab-panel="'+tid+'"]');if(ap)ap.hidden=false;}
},true);
var tipEl=null;
function showTip(tg){
  var tx=tg&&tg.getAttribute?tg.getAttribute("data-tooltip"):null;
  if(!tx)return;
  if(!tipEl){tipEl=document.createElement("div");tipEl.id="goat-viz-tooltip";document.body.appendChild(tipEl);}
  tipEl.textContent=tx;tipEl.style.display="block";
  var r=tg.getBoundingClientRect(),tr=tipEl.getBoundingClientRect();
  tipEl.style.left=Math.max(6,Math.min((window.innerWidth||400)-tr.width-6,r.left+(r.width-tr.width)/2))+"px";
  tipEl.style.top=(r.top-tr.height-6<6?r.bottom+6:r.top-tr.height-6)+"px";
}
function hideTip(){if(tipEl)tipEl.style.display="none";}
document.addEventListener("pointerover",function(e){var t=e.target&&e.target.closest?e.target.closest("[data-tooltip]"):null;if(t)showTip(t);},true);
document.addEventListener("pointerout",function(e){var t=e.target&&e.target.closest?e.target.closest("[data-tooltip]"):null;if(t)hideTip();},true);
})
