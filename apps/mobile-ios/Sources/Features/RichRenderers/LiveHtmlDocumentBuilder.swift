import Foundation
import Security
import SwiftUI

#if canImport(WebKit)
import WebKit
#endif
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

// MARK: - Hardened HTML Document & Script Builder

/// Constructs CSP-hardened, theme-synced HTML documents, isolated content-world bridge scripts,
/// reload-free theme updates, and incremental fragment patches.
public enum LiveHtmlDocumentBuilder {
    /// Page-world zero-egress lockdown injected at `.atDocumentStart` before any author script runs.
    public static let pageWorldEgressLockdownScript: String = """
    (function(){"use strict";
    var d=Object.getOwnPropertyDescriptor(window,"__goatSandboxEgressLocked");
    if(d&&d.value===true&&d.configurable===false&&d.writable===false)return;
    var def=Object.defineProperty,refApply=Reflect.apply;
    function lock(obj,key,val){if(!obj)return;try{delete obj[key];}catch(_e){}try{def(obj,key,{value:val,writable:false,configurable:false,enumerable:false});}catch(_e){}}
    lock(window,"__goatSandboxEgressLocked",true);
    function isBlocked(u){var s=String(u==null?"":u).replace(/[\\u0000-\\u0020]+/g,"").toLowerCase();return s.indexOf("//")===0||/^(?:https?:|wss?:)/.test(s);}
    var blocked=["RTCPeerConnection","webkitRTCPeerConnection","mozRTCPeerConnection","RTCDataChannel","Worker","SharedWorker","WebSocket","EventSource"];
    for(var i=0;i<blocked.length;i++){lock(window,blocked[i],undefined);}
    lock(window,"open",function(){return null;});
    if(typeof navigator!=="undefined"&&navigator){lock(navigator,"serviceWorker",undefined);lock(navigator,"mediaDevices",undefined);lock(navigator,"sendBeacon",function(){return false;});}
    if(typeof window.fetch==="function"){var origFetch=window.fetch;lock(window,"fetch",function(input,init){var u=typeof input==="string"?input:(input&&typeof input==="object"&&"url" in input?input.url:String(input));if(isBlocked(u)){return Promise.reject(new TypeError("Sandbox network egress blocked"));}return refApply(origFetch,this,[input,init]);});}
    if(typeof window.XMLHttpRequest==="function"&&window.XMLHttpRequest.prototype&&typeof window.XMLHttpRequest.prototype.open==="function"){var origOpen=window.XMLHttpRequest.prototype.open;lock(window.XMLHttpRequest.prototype,"open",function(m,u){if(isBlocked(u)){throw new TypeError("Sandbox network egress blocked");}return refApply(origOpen,this,arguments);});}
    })();
    """

    /// Builds the isolated `.defaultClient` content-world observer script so untrusted author scripts
    /// in `.page` world cannot access `webkit.messageHandlers` or `bridgeSecret`.
    public static func buildIsolatedBridgeScript(bridgeSecret: String, enableMcpRelay: Bool = false) -> String {
        let encodedSecret = LiveHtmlSecurityPolicy.serializeJSONLiteral(bridgeSecret)
        let mcpRelaySnippet: String
        if enableMcpRelay {
            mcpRelaySnippet = """
            var mcpHandler=handlers&&handlers.\(LiveHtmlSecurityPolicy.mcpAppHandlerName)?handlers.\(LiveHtmlSecurityPolicy.mcpAppHandlerName):null;
            window.addEventListener("message",function(ev){
              if(ev.source!==window)return;
              var d=ev.data;
              if(!d||typeof d!=="object"||d.jsonrpc!=="2.0"||typeof d.method!=="string")return;
              if(mcpHandler){try{mcpHandler.postMessage({secret:secret,message:d});}catch(_e){}}
            });
            """
        } else {
            mcpRelaySnippet = ""
        }
        return """
        (function(){"use strict";
        var secret=\(encodedSecret);
        var handlers=window.webkit&&window.webkit.messageHandlers?window.webkit.messageHandlers:null;
        var heightHandler=handlers&&handlers.\(LiveHtmlSecurityPolicy.heightHandlerName)?handlers.\(LiveHtmlSecurityPolicy.heightHandlerName):null;
        var readyHandler=handlers&&handlers.\(LiveHtmlSecurityPolicy.readyHandlerName)?handlers.\(LiveHtmlSecurityPolicy.readyHandlerName):null;
        var linkHandler=handlers&&handlers.\(LiveHtmlSecurityPolicy.openLinkHandlerName)?handlers.\(LiveHtmlSecurityPolicy.openLinkHandlerName):null;
        var errorHandler=handlers&&handlers.\(LiveHtmlSecurityPolicy.runtimeErrorHandlerName)?handlers.\(LiveHtmlSecurityPolicy.runtimeErrorHandlerName):null;
        // RN reportError (LiveVisualWebView.tsx:561-574): script errors and unhandled rejections, ResizeObserver noise skipped.
        function reportError(msg){
          var text=String(msg||"Render error");
          if(text.indexOf("ResizeObserver loop")!==-1)return;
          if(errorHandler){try{errorHandler.postMessage({secret:secret,message:text.slice(0,500)});}catch(_e){}}
        }
        window.addEventListener("error",function(e){reportError(e&&(e.message||String(e.error||"")));});
        window.addEventListener("unhandledrejection",function(e){var r=e&&e.reason;reportError(r&&r.message?r.message:String(r||"Unhandled rejection"));});
        \(mcpRelaySnippet)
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
          if(/^https:\\/\\//i.test(href)){
            ev.preventDefault();
            if(linkHandler){try{linkHandler.postMessage({secret:secret,href:href});}catch(_e){}}
          }else if(href.charAt(0)!=="#"){
            ev.preventDefault();
          }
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
        })();
        """
    }

    /// Builds the complete hardened HTML document loaded at `about:blank`.
    /// Note: For `.svg` mode, CSP uses `script-src 'none'` (strictly static, zero inline script tags).
    /// When `isFinal == false`, author `<script>` tags are stripped so non-final streaming shells never execute scripts prematurely.
    public static func buildDocument(
        fragment: String,
        mode: LiveHtmlRenderMode,
        palette: GoatColorPalette,
        colorScheme: ColorScheme,
        bridgeSecret: String,
        fontScale: CGFloat = 1.0,
        fullscreen: Bool = false,
        isFinal: Bool = true
    ) -> String {
        let appearance = colorScheme == .dark ? "dark" : "light"
        let sanitizedBody = LiveHtmlSecurityPolicy.sanitizeFragment(fragment, mode: mode, stripScripts: !isFinal)
        let themeCSS = LiveHtmlThemeTokens.rootCSSRule(for: palette, colorScheme: colorScheme, fontScale: fontScale)
        let csp = LiveHtmlSecurityPolicy.csp(for: mode)

        let renderedContent: String
        if mode == .svg {
            renderedContent = #"<div class="goat-svg-stage">"# + sanitizedBody + "</div>"
        } else {
            renderedContent = sanitizedBody
        }

        let kitCSS = """
        :root{--hairline-width:1px}
        @media (resolution >= 1.5x){:root{--hairline-width:0.5px}}
        *,*::before,*::after{box-sizing:border-box}
        html{background:transparent;color:var(--color-foreground);font-family:var(--font-sans);font-size:max(12px,calc(14px * var(--goat-font-scale,1)));line-height:1.5;-webkit-font-smoothing:antialiased;-webkit-text-size-adjust:100%;scrollbar-width:none}
        html::-webkit-scrollbar{display:none}
        body{margin:0;padding:\(fullscreen ? "16px" : "0");background:\(fullscreen ? "var(--color-screen)" : "transparent");color:var(--color-foreground);overflow-x:hidden}
        #goat-viz-root{width:100%;min-width:0;overflow-y:\(fullscreen ? "visible" : "hidden")}
        .goat-svg-stage{width:100%;display:flex;align-items:center;justify-content:center;padding:8px}
        .goat-svg-stage svg{max-width:100%;height:auto;display:block}
        svg,canvas,img{max-width:100%;display:block}
        a{color:var(--color-focus);text-decoration:underline;text-underline-offset:2px}
        table{width:100%;border-collapse:collapse;font-size:13px;font-variant-numeric:tabular-nums}
        th,td{padding:7px 10px;border-bottom:var(--hairline-width) solid var(--color-border);text-align:left}
        th{color:var(--color-foreground-muted);background:var(--muted);font-weight:600}
        code,pre{font-family:var(--font-mono)}
        .card,.stat-card{background:var(--color-card);color:var(--color-foreground);border:var(--hairline-width) solid var(--color-border);border-radius:var(--radius);padding:12px 14px}
        .viz-grid,.stat-grid{display:grid;gap:10px;grid-template-columns:repeat(auto-fit,minmax(min(100%,144px),1fr))}
        """

        // Keep static `.svg` documents 100% script-free (`script-src 'none'`).
        // For interactive documents, only include the zero-egress lockdown inline; the secret-authenticated
        // height/ready/link bridge runs strictly in the isolated `.defaultClient` WKContentWorld so author
        // scripts in `.page` world can never inspect `bridgeSecret` or `webkit.messageHandlers`.
        _ = bridgeSecret
        let headScriptTag: String
        if mode == .svg {
            headScriptTag = ""
        } else {
            headScriptTag = "<script>\(pageWorldEgressLockdownScript)</script>"
        }

        return """
        <!doctype html>
        <html class="\(appearance)" data-theme="\(appearance)">
        <head>
        <meta charset="utf-8">
        <meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
        <meta http-equiv="x-dns-prefetch-control" content="off">
        <meta http-equiv="Content-Security-Policy" content="\(csp)">
        <style id="goat-theme">\(themeCSS)\(kitCSS)</style>
        \(headScriptTag)
        </head>
        <body><div id="goat-viz-root">\(renderedContent)</div></body>
        </html>
        """
    }

    /// Generates a guaranteed syntactically valid, reload-free JavaScript snippet that updates theme variables
    /// live on Light/Dark switch (JSON-serialized so quoted font stacks never break JS syntax).
    public static func buildThemeUpdateScript(
        palette: GoatColorPalette,
        colorScheme: ColorScheme,
        fontScale: CGFloat = 1.0
    ) -> String {
        let modeName = colorScheme == .dark ? "dark" : "light"
        let pairs = LiveHtmlThemeTokens.cssVariables(for: palette, colorScheme: colorScheme, fontScale: fontScale)
        var varsDict: [String: String] = [:]
        for (key, value) in pairs {
            varsDict[key] = LiveHtmlSecurityPolicy.sanitizeCSSValue(value)
        }
        let payload: [String: Any] = [
            "type": "goat/theme",
            "mode": modeName,
            "tokens": varsDict,
        ]
        let hostContextNotification: [String: Any] = [
            "jsonrpc": "2.0",
            "method": "ui/notifications/host-context-changed",
            "params": [
                "theme": modeName,
                "styles": ["variables": varsDict],
            ],
        ]
        let encodedPayload = LiveHtmlSecurityPolicy.serializeJSONLiteral(payload)
        let encodedHostContext = LiveHtmlSecurityPolicy.serializeJSONLiteral(hostContextNotification)

        return """
        (function(){
          var p=\(encodedPayload);
          var root=document.documentElement;
          if(root){
            var isDark=p.mode==="dark";
            root.classList.toggle("dark",isDark);
            root.classList.toggle("light",!isDark);
            root.setAttribute("data-theme",p.mode);
            root.style.colorScheme=p.mode;
            var tokens=p.tokens||{};
            var keys=Object.keys(tokens);
            for(var i=0;i<keys.length;i++){root.style.setProperty(keys[i],tokens[keys[i]]);}
          }
          if(typeof window.__goatVizApplyTheme==="function"){try{window.__goatVizApplyTheme(p);}catch(_e){}}
          try{window.postMessage(\(encodedHostContext),"*");}catch(_e){}
          try{window.dispatchEvent(new CustomEvent("themechange",{detail:p}));}catch(_e){}
        })();
        """
    }

    /// Generates a reload-free DOM reconciliation patch script for streaming HTML/SVG updates.
    /// Reconciles matching DOM nodes in place (preserving live `<input>`/`<textarea>`/`<select>` user state)
    /// and executes inline scripts strictly ONCE when `isFinal == true` (`data-goat-executed="1"`).
    public static func buildFragmentPatchScript(
        fragment: String,
        mode: LiveHtmlRenderMode,
        isFinal: Bool = true
    ) -> String {
        let sanitized = LiveHtmlSecurityPolicy.sanitizeFragment(fragment, mode: mode, stripScripts: false)
        let wrapped = mode == .svg ? #"<div class="goat-svg-stage">"# + sanitized + "</div>" : sanitized
        let encodedHTML = LiveHtmlSecurityPolicy.serializeJSONLiteral(wrapped)
        let activateScripts = (isFinal && mode != .svg) ? "true" : "false"
        let isFinalFlag = isFinal ? "true" : "false"
        return """
        (function(){
          var root=document.getElementById("goat-viz-root");
          if(!root)return;
          var isFinal=\(isFinalFlag);
          var tpl=document.createElement("template");
          tpl.innerHTML=\(encodedHTML);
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
          if(\(activateScripts)&&scripts.length>0&&root.getAttribute("data-goat-executed")!=="1"){
            root.setAttribute("data-goat-executed","1");
            for(var j=0;j<scripts.length;j++){
              var en=scripts[j];
              if(en.type&&en.type!=="text/javascript"&&en.type!=="application/javascript"&&en.type!=="module")continue;
              var ex=document.createElement("script");
              if(en.type)ex.type=en.type;
              ex.textContent=en.text;
              root.appendChild(ex);
            }
          }
        })();
        """
    }

    /// Generates an MCP App JSON-RPC delivery script (tool result or host context update).
    public static func buildMcpAppDeliveryScript(jsonRPCObject: [String: Any]) -> String {
        let encoded = LiveHtmlSecurityPolicy.serializeJSONLiteral(jsonRPCObject)
        return """
        (function(){
          var msg=\(encoded);
          if(typeof window.__goatMcpAppReceive==="function"){window.__goatMcpAppReceive(msg);}
          else{window.postMessage(msg,"*");}
        })();
        """
    }
}

