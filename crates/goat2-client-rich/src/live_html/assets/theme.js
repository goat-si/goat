(function(p,hostContext){
  if(typeof window.__goatVizApplyTheme==="function"){try{window.__goatVizApplyTheme(p);}catch(_e){}return;}
  var root=document.documentElement;
  if(root){
    root.classList.toggle("dark",p.mode==="dark");
    root.classList.toggle("light",p.mode==="light");
    root.setAttribute("data-theme",p.mode);
    root.style.colorScheme=p.mode;
    var keys=Object.keys(p.tokens);
    for(var i=0;i<keys.length;i++){root.style.setProperty(keys[i],p.tokens[keys[i]]);}
  }
  try{window.postMessage(hostContext,"*");}catch(_e){}
  try{window.dispatchEvent(new CustomEvent("themechange",{detail:p}));}catch(_e){}
})
