import Foundation
import SwiftUI

/// The page an HTML artifact is loaded as. The web gives an artifact a frame of its own and adds only the lockdown
/// (`crates/goat2-host-assets/src/artifact_render/mod.rs`), so the page keeps its `<html>` and `<body>`, its load events and
/// its scrolling. This does the same, behind the policy every other visual has.
extension LiveHtmlDocumentBuilder {
    /// Whether the text brings a page of its own rather than a fragment.
    static func isStandaloneDocument(_ html: String) -> Bool {
        html.range(of: #"<(?:!doctype|html|body)\b"#, options: [.regularExpression, .caseInsensitive]) != nil
    }

    /// The shared core's page for `html`, which every GOAT app loads as it is. Nil, and the page is built below, when
    /// - the core is older than the artifact surface: it answers with a themed shell around a text cut at 256 KiB,
    /// - its policy and then its lockdown do not come before every other script,
    /// - it has no viewport, which an iPhone would lay out as wide as a desktop, or
    /// - the text needs what only this app adds: GOAT's chart runtime, or the `goat` bridge.
    static func corePage(_ answer: String, for html: String) -> String? {
        guard !needsChartRuntime(html), html.range(of: #"\bgoat\s*\."#, options: .regularExpression) == nil,
              let page = RustRichContentBridge.decodeLiveHtmlDocumentEnvelope(answer)?.html, !page.contains("id=\"goat-theme\""),
              page.range(of: #"<meta\b[^>]*\bname\s*=\s*["']?viewport\b"#, options: [.regularExpression, .caseInsensitive]) != nil,
              let policy = page.range(of: "http-equiv=\"Content-Security-Policy\""),
              let policyEnd = page[policy.upperBound...].firstIndex(of: ">"),
              page[policy.upperBound..<policyEnd].contains("default-src 'none'"),
              let script = page.range(of: "<script", options: .caseInsensitive), policyEnd < script.lowerBound,
              let scriptEnd = page.range(of: "</script", options: .caseInsensitive, range: script.upperBound..<page.endIndex),
              page[script.upperBound..<scriptEnd.lowerBound].contains("__goatSandboxEgressLocked") else { return nil }
        return page
    }

    /// The policy and the lockdown come before the first byte of the artifact. A page of its own then continues in the same
    /// open `<head>`: an HTML parser skips its second doctype and head, and adds its `<html>` attributes to the first one.
    /// Neither a page nor a fragment gets GOAT's styles or theme: it looks as it does in every other GOAT app.
    static func buildArtifactDocument(html rawHTML: String, colorScheme: ColorScheme) -> String {
        // Anywhere but at the start of a file a byte order mark is a character, which would open the body with a blank line.
        let html = rawHTML.unicodeScalars.first == "\u{FEFF}" ? String(rawHTML.unicodeScalars.dropFirst()) : rawHTML
        let standalone = isStandaloneDocument(html)
        let hasChart = needsChartRuntime(html)
        var scripts = "<script>\(pageWorldEgressLockdownScript)</script>"
        // A saved visual brings its own copy of the bridge, which cannot be defined twice.
        if !html.contains("__goatBridge") {
            scripts += "<script>\(buildGoatBridgeScript(colorScheme: colorScheme))</script>"
        }
        if hasChart {
            scripts += "<script id=\"goat-viz-chart-runtime\">\(offlineChartRuntimeScript)</script>"
        }
        let content = LiveHtmlSecurityPolicy.sanitizeFragment(rewriteExternalChartScripts(html), mode: .liveHtml)
        return """
        <!doctype html>
        <html>
        <head>
        <meta charset="utf-8">
        <meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
        <meta http-equiv="x-dns-prefetch-control" content="off">
        <meta http-equiv="Content-Security-Policy" content="\(LiveHtmlSecurityPolicy.csp(for: .liveHtml))">
        <style id="goat-document">\(standalone ? pageCSS : "")\(hasChart ? chartCSS : "")</style>
        \(scripts)
        \(standalone ? content : "</head><body>" + content + "</body></html>")
        """
    }

    /// The page touches the edges of the screen. Only a visual saved from a chat has the root: it was saved as a card that clips
    /// its content (which breaks `position: sticky`) and leaves the space around it to the chat.
    private static let pageCSS = "html{-webkit-text-size-adjust:100%}body{margin:0;padding:0;overflow-y:visible}"
        + "#goat-viz-root{overflow-y:visible!important;padding:16px}"

    /// GOAT's chart runtime reads its colors from these, and takes dark ones without them. The page is on a white canvas, and
    /// its own values win.
    private static let chartCSS: String = {
        let names: Set<String> = ["--foreground", "--muted-foreground", "--border", "--card"]
        let values = LiveHtmlThemeTokens.cssVariables(for: .light, colorScheme: .light, fontScale: 1).filter { names.contains($0.0) }
        return ":where(:root){" + values.map { $0.0 + ":" + $0.1 + ";" }.joined() + "}"
    }()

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
