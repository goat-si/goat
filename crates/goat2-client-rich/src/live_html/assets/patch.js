(function(html,isFinal,runScripts,chartRuntime){
  var root=document.getElementById("goat-viz-root");
  if(!root)return;
  var tpl=document.createElement("template");
  tpl.innerHTML=html;
  var scripts=[];
  var found=tpl.content.querySelectorAll("script");
  for(var i=0;i<found.length;i++){
    var sc=found[i];
    scripts.push({type:sc.type||"",text:sc.textContent||""});
    if(sc.parentNode)sc.parentNode.removeChild(sc);
  }
  function syncNode(cur,next){
    if(cur.nodeType!==next.nodeType)return false;
    if(cur.nodeType===3||cur.nodeType===8){
      if(cur.nodeValue!==next.nodeValue)cur.nodeValue=next.nodeValue;
      return true;
    }
    if(cur.nodeType!==1||cur.tagName!==next.tagName||cur.namespaceURI!==next.namespaceURI)return false;
    var cAttrs=Array.prototype.slice.call(cur.attributes||[]);
    for(var a=0;a<cAttrs.length;a++){
      var cname=cAttrs[a].name;
      if(cname==="data-goat-executed")continue;
      if(!next.hasAttribute(cname))cur.removeAttribute(cname);
    }
    var nAttrs=Array.prototype.slice.call(next.attributes||[]);
    for(var b=0;b<nAttrs.length;b++){
      var nname=nAttrs[b].name,nval=nAttrs[b].value;
      if(!isFinal&&nname.toLowerCase().indexOf("on")===0)continue;
      if(cur.getAttribute(nname)!==nval)cur.setAttribute(nname,nval);
    }
    syncChildren(cur,next);
    return true;
  }
  function syncChildren(target,source){
    var src=Array.prototype.slice.call(source.childNodes);
    var curKids=Array.prototype.slice.call(target.childNodes);
    for(var k=0;k<src.length;k++){
      var nextChild=src[k],curChild=curKids[k];
      if(!curChild){
        target.appendChild(nextChild);
      }else if(!syncNode(curChild,nextChild)){
        target.replaceChild(nextChild,curChild);
      }
    }
    while(target.childNodes.length>src.length){
      target.removeChild(target.lastChild);
    }
  }
  syncChildren(root,tpl.content);
  if(runScripts&&root.getAttribute("data-goat-executed")!=="1"){
    root.setAttribute("data-goat-executed","1");
    if(chartRuntime&&!document.getElementById("goat-viz-chart-runtime")){
      var rt=document.createElement("script");
      rt.id="goat-viz-chart-runtime";
      rt.textContent=chartRuntime;
      (document.head||root).appendChild(rt);
    }
    for(var j=0;j<scripts.length;j++){
      var en=scripts[j];
      if(en.type&&en.type!=="text/javascript"&&en.type!=="application/javascript"&&en.type!=="module")continue;
      var ex=document.createElement("script");
      if(en.type)ex.type=en.type;
      ex.textContent=en.text;
      root.appendChild(ex);
    }
  }
})
