(function(secret){"use strict";
if(window.__goatErrorsHooked)return;
window.__goatErrorsHooked=true;
var handlers=window.webkit&&window.webkit.messageHandlers?window.webkit.messageHandlers:null;
var handler=handlers?handlers.goatVisualError:null;
function report(message){
  var text=String(message||"Render error");
  if(!handler||text.indexOf("ResizeObserver loop")!==-1)return;
  try{handler.postMessage({secret:secret,message:text.slice(0,500)});}catch(_e){}
}
window.addEventListener("error",function(e){report(e&&(e.message||String(e.error||"")));});
window.addEventListener("unhandledrejection",function(e){var r=e&&e.reason;report(r&&r.message?r.message:String(r||"Unhandled rejection"));});
})
