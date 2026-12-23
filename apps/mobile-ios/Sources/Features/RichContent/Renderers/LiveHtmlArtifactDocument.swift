import Foundation
import SwiftUI

/// The page an HTML artifact is loaded as. The web gives an artifact a frame of its own and adds only the lockdown
/// (`crates/goat2-host-assets/src/artifact_render/mod.rs`), so the page keeps its `<html>` and `<body>`, its load events and
/// its scrolling. This does the same, behind the policy every other visual has.
extension LiveHtmlDocumentBuilder {
    /// Whether the text brings a page of its own. Otherwise it is a fragment that needs GOAT's styles.
    static func isStandaloneDocument(_ html: String) -> Bool {
        html.range(of: #"<(?:!doctype|html|body)\b"#, options: [.regularExpression, .caseInsensitive]) != nil
    }

    /// The policy and the lockdown come before the first byte of the artifact. A page of its own then continues in the same
    /// open `<head>`: an HTML parser skips its second doctype and head, and adds its `<html>` attributes to the first one.
    static func buildArtifactDocument(html: String, palette: GoatColorPalette, colorScheme: ColorScheme) -> String {
        let standalone = isStandaloneDocument(html)
        let appearance = colorScheme == .dark ? "dark" : "light"
        let styles = standalone
            ? "html{-webkit-text-size-adjust:100%}body{margin:0;padding:0;overflow-y:visible}"
            : LiveHtmlThemeTokens.rootCSSRule(for: palette, colorScheme: colorScheme) + buildKitCSS(fullscreen: true, document: true)
        var scripts = "<script>\(pageWorldEgressLockdownScript)</script>"
        // A saved visual brings its own copy of the bridge, which cannot be defined twice.
        if !html.contains("__goatBridge") {
            scripts += "<script>\(buildGoatBridgeScript(colorScheme: colorScheme))</script>"
        }
        if needsChartRuntime(html) {
            scripts += "<script id=\"goat-viz-chart-runtime\">\(offlineChartRuntimeScript)</script>"
        }
        let content = LiveHtmlSecurityPolicy.sanitizeFragment(rewriteExternalChartScripts(html), mode: .liveHtml)
        return """
        <!doctype html>
        <html\(standalone ? "" : " class=\"\(appearance)\" data-theme=\"\(appearance)\"")>
        <head>
        <meta charset="utf-8">
        <meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
        <meta http-equiv="x-dns-prefetch-control" content="off">
        <meta http-equiv="Content-Security-Policy" content="\(LiveHtmlSecurityPolicy.csp(for: .liveHtml))">
        <style id="goat-document">\(styles)</style>
        \(scripts)
        \(standalone ? content : "</head><body><div id=\"goat-viz-root\">\(content)</div></body></html>")
        """
    }

    /// Reports script errors from the page's first line on. The rest of the bridge starts at the end of the document, after
    /// the page's own scripts ran.
    static func buildEarlyErrorScript(bridgeSecret: String) -> String {
        """
        (function(){"use strict";
        if(window.__goatErrorsHooked)return;
        window.__goatErrorsHooked=true;
        var secret=\(LiveHtmlSecurityPolicy.serializeJSONLiteral(bridgeSecret));
        var handlers=window.webkit&&window.webkit.messageHandlers?window.webkit.messageHandlers:null;
        var handler=handlers?handlers.\(LiveHtmlSecurityPolicy.runtimeErrorHandlerName):null;
        function report(message){
          var text=String(message||"Render error");
          if(!handler||text.indexOf("ResizeObserver loop")!==-1)return;
          try{handler.postMessage({secret:secret,message:text.slice(0,500)});}catch(_e){}
        }
        window.addEventListener("error",function(e){report(e&&(e.message||String(e.error||"")));});
        window.addEventListener("unhandledrejection",function(e){var r=e&&e.reason;report(r&&r.message?r.message:String(r||"Unhandled rejection"));});
        })();
        """
    }
}
