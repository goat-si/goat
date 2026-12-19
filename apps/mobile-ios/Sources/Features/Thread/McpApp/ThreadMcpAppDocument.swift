import Foundation

/// The outer document owns the only frame and the isolated relay accepts messages from that frame alone.
enum ThreadMcpAppDocument {
    static func allowsNavigation(_ url: URL, asset: URL) -> Bool {
        url.absoluteString == "about:blank" || url == asset
    }

    static func accept(_ envelope: [String: Any], secret: String, generation: Int) -> Data? {
        guard envelope["secret"] as? String == secret,
              envelope["generation"] as? Int == generation,
              envelope["source"] as? Bool == true,
              let message = envelope["message"],
              JSONSerialization.isValidJSONObject(message) else { return nil }
        return try? JSONSerialization.data(withJSONObject: message)
    }

    private static func jsonString(_ value: String) -> String {
        let data = try! JSONSerialization.data(withJSONObject: [value])
        let encoded = String(decoding: data, as: UTF8.self)
        return String(encoded.dropFirst().dropLast()).replacingOccurrences(of: "<", with: "\\u003c")
    }

    static func html(asset: URL) -> String {
        return """
        <!doctype html><html><head><meta name="viewport" content="width=device-width, initial-scale=1">
        <style>html,body{margin:0;width:100%;height:100%;overflow:hidden}iframe{border:0;width:100%;height:100%}</style></head>
        <body><iframe id="app" sandbox="allow-scripts allow-forms"></iframe></body></html>
        """
    }

    static func relay(secret: String, generation: Int, asset: URL) -> String {
        let secretValue = jsonString(secret)
        let source = jsonString(asset.absoluteString)
        return """
        (() => {
          const secret = \(secretValue), generation = \(generation);
          let loads = 0, live = true;
          const frame = document.getElementById('app');
          if (!frame) return;
          frame.addEventListener('load', () => {
            if (++loads > 1 && live) {
              live = false;
              window.webkit.messageHandlers.mcpRelay.postMessage({secret,generation,source:true,navigated:true});
            }
          });
          window.addEventListener('message', event => {
            if (!live || event.source !== frame.contentWindow) return;
            const active = !!(navigator.userActivation && navigator.userActivation.isActive && document.activeElement === frame);
            window.webkit.messageHandlers.mcpRelay.postMessage({secret,generation,source:true,active,message:event.data});
          });
          window.__goatMcpPost = message => { if (live && frame.contentWindow) frame.contentWindow.postMessage(message, '*'); };
          frame.src = \(source);
        })();
        """
    }
}
