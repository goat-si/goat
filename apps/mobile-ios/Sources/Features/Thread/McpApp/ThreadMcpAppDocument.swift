import Foundation

/// The outer document owns the only frame and the isolated relay accepts messages from that frame alone.
enum ThreadMcpAppDocument {
    static func allowsNavigation(_ url: URL, asset: URL) -> Bool {
        url.absoluteString == "about:blank" || url == asset
    }

    /// The app's message as the relay sent it: JSON text within the host's limit, passed on as its UTF-8 bytes without being
    /// decoded and encoded again on the main actor (independent review P1-5).
    static func accept(_ envelope: [String: Any], secret: String, generation: Int) -> Data? {
        guard envelope["secret"] as? String == secret,
              envelope["generation"] as? Int == generation,
              envelope["source"] as? Bool == true,
              let json = envelope["json"] as? String,
              json.utf8.count <= ThreadMcpAppHost.maxMessageBytes else { return nil }
        return Data(json.utf8)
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
          const secret = \(secretValue), generation = \(generation), limit = \(ThreadMcpAppHost.maxMessageBytes);
          const relay = body => window.webkit.messageHandlers.mcpRelay.postMessage(Object.assign({secret,generation,source:true}, body));
          const requestId = data => (data && typeof data === 'object' && typeof data.method === 'string' &&
            (typeof data.id === 'string' || (typeof data.id === 'number' && isFinite(data.id)))) ? data.id : null;
          let loads = 0, live = true;
          const frame = document.getElementById('app');
          if (!frame) return;
          frame.addEventListener('load', () => {
            if (!live) return;
            if (++loads === 1) { relay({loaded:true}); return; }
            live = false;
            relay({navigated:true});
          });
          window.addEventListener('message', event => {
            if (!live || event.source !== frame.contentWindow) return;
            const active = !!(navigator.userActivation && navigator.userActivation.isActive && document.activeElement === frame);
            let json;
            try { json = JSON.stringify(event.data); } catch (_) { json = undefined; }
            const id = requestId(event.data);
            if (typeof json !== 'string') { if (id !== null) relay({rejected:'not-json', id}); return; }
            // Over the host's limit the message never leaves the page; only its id goes back for the error reply.
            if (json.length > limit / 3 && new TextEncoder().encode(json).byteLength > limit) {
              if (id !== null) relay({rejected:'too-large', id});
              return;
            }
            relay({active, json});
          });
          window.__goatMcpPost = message => { if (live && frame.contentWindow) frame.contentWindow.postMessage(message, '*'); };
          frame.src = \(source);
        })();
        """
    }
}
