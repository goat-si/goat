import SwiftUI
import WebKit
import XCTest
#if canImport(AppKit)
import AppKit
#endif
@testable import GoatMobileiOSCore

/// HTML artifacts up to 1 MiB, never cut, on a full page that scrolls itself. The pages run in a real web view.
@MainActor
final class Build26ArtifactHtmlTests: XCTestCase {
    #if canImport(AppKit)
    // MARK: - In the viewer

    /// More than an artifact holds is not drawn at all, and the source is one tap away.
    func testMoreThanOneMiBIsNeverCutAndOffersItsSource() async throws {
        let html = Self.page(body: Self.filler(1_048_000), script: "window.tail='ran';", total: 1_048_577)
        let viewer = try await ArtifactViewerHost(html: html)
        defer { viewer.close() }
        await viewer.settle()
        XCTAssertNil(viewer.find(WKWebView.self), "half a page must not be shown as the page")
        XCTAssertFalse(viewer.model.showSource)
        try viewer.clickDownTheScreen { viewer.model.showSource }
        XCTAssertTrue(viewer.model.showSource)
    }

    /// The page runs behind the same policy as every visual: locked down before its first script, with no way out.
    func testAPageStaysInsideTheSandbox() async throws {
        let html = """
        <!doctype html><html><head><base href="https://evil.example/"><meta http-equiv="refresh" content="0;url=https://evil.example/">
        <script>window.first=[window.__goatSandboxEgressLocked===true,typeof WebSocket,typeof RTCPeerConnection,window.open('https://evil.example')===null].join()</script>
        </head><body><iframe src="https://evil.example/"></iframe><script>
        window.blocked=[];document.addEventListener('securitypolicyviolation',function(e){window.blocked.push(e.effectiveDirective)});
        var i=new Image();i.src='https://evil.example/x.png';
        fetch('https://evil.example/').then(function(){window.tail='leaked'},function(){window.tail='refused'});
        location.href='https://evil.example/gone';
        </script></body></html>
        """
        let viewer = try await ArtifactViewerHost(html: html)
        defer { viewer.close() }
        let web = try await viewer.webView()
        let tail = await viewer.poll(web, "window.tail", until: { $0 == "refused" })
        XCTAssertEqual(tail, "refused")
        let first = await viewer.poll(web, "window.first", until: { $0 != nil })
        XCTAssertEqual(first, "true,undefined,undefined,true")
        let blocked = await viewer.poll(web, "window.blocked.join()", until: { $0 == "img-src" })
        XCTAssertEqual(blocked, "img-src")
        let left = await viewer.poll(web, "[document.querySelectorAll('iframe,base').length,location.href].join()", until: { $0 == "0,about:blank" })
        XCTAssertEqual(left, "0,about:blank")
    }

    /// The error of one version does not stay over the next one. The banner takes its height from the page.
    func testANewPageDropsTheErrorOfTheOldOne() async throws {
        func view(_ script: String) -> LiveHtmlWebView {
            LiveHtmlWebView(fragment: "<!doctype html><body><script>" + script + "</script></body>", chromeStyle: .document)
        }
        let host = NSHostingView(rootView: view("missing()"))
        let window = Self.window(host)
        defer { window.close() }
        func height(_ done: (CGFloat) -> Bool) async -> CGFloat {
            var last: CGFloat = 0
            for _ in 0..<100 {
                host.layoutSubtreeIfNeeded()
                last = ArtifactViewerHost.find(WKWebView.self, in: host)?.frame.height ?? 0
                if done(last) { return last }
                // discipline-allow: test-fixed-sleep Bounded poll for the banner.
                try? await Task.sleep(for: .milliseconds(50))
            }
            return last
        }
        let full = host.bounds.height
        let withBanner = await height { $0 > 0 && $0 < full - 20 }
        XCTAssertLessThan(withBanner, full - 20, "the first page reports its error")
        host.rootView = view("window.tail='ran'")
        let after = await height { $0 == full }
        XCTAssertEqual(after, full)
    }

    // MARK: - The shared core's limit

    /// The core refuses a text: the page is not built here instead, and the notice stands in its place.
    func testARefusalOfTheCoreIsNotWorkedAround() async throws {
        func load(_ answer: String?) async -> (refusal: RichRustSizeRefusal?, loaded: Bool) {
            var refusal: RichRustSizeRefusal?
            let coordinator = LiveHtmlWebViewCoordinator(
                mode: .liveHtml, sourceURL: nil, bridgeSecret: "s3cret", allowedFrameDomains: [], mcpChannel: nil, onHeightChange: { _ in },
                onReady: {}, onOpenExternalURL: nil, onMcpAppMessage: nil, onProcessTerminated: {})
            coordinator.onSizeRefused = { refusal = $0 }
            coordinator.artifactEnvelope = { _, _, _ in answer }
            coordinator.markContentRulesReadyWithoutNetworkBlock()
            let web = WKWebView(frame: .zero)
            coordinator.sync(webView: web, fragment: "<!doctype html><p>x</p>", sourceURL: nil, palette: .light, colorScheme: .light,
                             mode: .liveHtml, isFinal: true, fullscreen: true, reloadGeneration: 0, isDocument: true)
            let loaded = web.isLoading
            // The refusal comes a turn later, never while SwiftUI updates the view.
            for _ in 0..<5 { await Task.yield() }
            return (refusal, loaded)
        }
        let refused = await load(#"{"schemaVersion":1,"ok":false,"error":{"code":"too_large","message":"m","actualBytes":1300000,"maxBytes":1048576}}"#)
        XCTAssertEqual(refused.refusal, RichRustSizeRefusal(actualBytes: 1_300_000, maxBytes: 1_048_576))
        XCTAssertFalse(refused.loaded, "no page of our own instead")
        for answer in [nil, #"{"schemaVersion":1,"ok":true,"data":{"html":"<p>x</p>","csp":""}}"#, #"{"schemaVersion":1,"ok":false,"error":{"code":"invalid_json","message":"m"}}"#] {
            let taken = await load(answer)
            XCTAssertNil(taken.refusal)
            XCTAssertTrue(taken.loaded)
        }
    }

    // MARK: - Pages

    private static func window(_ host: NSView) -> NSWindow {
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 360, height: 700), styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.animationBehavior = .none
        window.contentView = host
        window.orderFront(nil)
        return window
    }

    /// Text that no parser step changes, in a comment like the data of an inlined picture.
    static func filler(_ bytes: Int) -> String { "<!--" + String(repeating: "a", count: bytes - 7) + "-->" }

    /// A page of exactly `total` bytes whose script comes last.
    static func page(body: String, script: String, total: Int) -> String {
        let head = "<!doctype html><html><head><title>t</title></head><body>" + body + "<script>" + script + "//"
        let tail = "\n</script></body></html>"
        return head + String(repeating: "x", count: total - head.utf8.count - tail.utf8.count) + tail
    }
    #endif

    // MARK: - Rules

    /// Without the surface the core would keep the limit of a visual in a chat.
    func testTheCoreIsAskedForAnArtifact() throws {
        func options(_ json: String?) throws -> [String: Any] {
            try XCTUnwrap(JSONSerialization.jsonObject(with: Data(XCTUnwrap(json).utf8)) as? [String: Any])
        }
        XCTAssertEqual(try options(RustRichContentBridge.artifactOptions(palette: .light, colorScheme: .light))["surface"] as? String, "artifact-document")
        let inline = RustRichContentBridge.encodeLiveHtmlOptions(
            mode: .liveHtml, palette: .light, colorScheme: .light, bridgeSecret: "", fontScale: 1, fullscreen: false, compact: false,
            isFinal: true, includeIsolatedBridgeScript: true)
        XCTAssertNil(try options(inline)["surface"])
    }

    func testARefusalIsReadWithItsSizesInEitherPlace() {
        let sizes = RichRustSizeRefusal(actualBytes: 9, maxBytes: 5)
        for json in [#"{"schemaVersion":1,"ok":false,"error":{"code":"too_large","message":"m","exceededLimit":true,"actualBytes":9,"maxBytes":5}}"#,
                     #"{"schemaVersion":1,"ok":false,"exceededLimit":true,"actualBytes":9,"maxBytes":5,"error":{"code":"too_large","message":"m"}}"#] {
            XCTAssertEqual(RustRichContentBridge.decodeSizeRefusal(json), sizes)
        }
        XCTAssertEqual(RustRichContentBridge.decodeSizeRefusal(#"{"schemaVersion":1,"ok":false,"error":{"code":"too_large"}}"#),
                       RichRustSizeRefusal(actualBytes: nil, maxBytes: nil))
        XCTAssertNil(RustRichContentBridge.decodeSizeRefusal(#"{"schemaVersion":1,"ok":false,"error":{"code":"invalid_json"}}"#))
        XCTAssertNil(RustRichContentBridge.decodeSizeRefusal("not json"))
    }

    func testNothingShortensAPage() {
        let html = Self.longText + "<script>tail()</script>"
        XCTAssertTrue(LiveHtmlSecurityPolicy.sanitizeFragment(html, mode: .liveHtml).hasSuffix("<script>tail()</script>"))
        // "Save as artifact" writes the whole visual too.
        XCTAssertTrue(LiveHtmlDocumentBuilder.buildDocument(
            fragment: html, mode: .liveHtml, palette: .light, colorScheme: .light, bridgeSecret: "").contains("<script>tail()</script>"))
    }

    func testTheCoresPageIsLoadedAsItIsUnlessItIsOldOrUnsafe() throws {
        func answer(_ page: String) throws -> String {
            let data = try JSONSerialization.data(withJSONObject: ["schemaVersion": 1, "ok": true, "data": ["html": page, "csp": "x"]] as [String: Any])
            return try XCTUnwrap(String(data: data, encoding: .utf8))
        }
        let html = "<!doctype html><body class=\"night\">x</body>"
        let policy = "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'\">"
        let viewport = "<meta name=\"viewport\" content=\"width=device-width\">", lock = "<script>__goatSandboxEgressLocked</script>"
        func core(_ head: String) -> String { "<!doctype html><html><head>" + head + "</head><body class=\"night\">x</body></html>" }
        let page = core(viewport + policy + lock)
        XCTAssertEqual(LiveHtmlDocumentBuilder.corePage(try answer(page), for: html), page)
        // A core without the surface puts a themed shell around a cut text.
        let old = viewport + policy + "<style id=\"goat-theme\"></style>" + lock
        let weak = policy.replacingOccurrences(of: "default-src 'none'", with: "default-src *")
        for head in [old, viewport + "<script>early()</script>" + policy + lock, viewport + policy + "<script>early()</script>" + lock,
                     viewport + weak + lock, viewport + policy, viewport + lock, policy + lock, ""] {
            XCTAssertNil(LiveHtmlDocumentBuilder.corePage(try answer(core(head)), for: html), head)
        }
        XCTAssertNotNil(LiveHtmlDocumentBuilder.corePage(try answer(page), for: "<body>trygoat.ai</body>"))
        for needsApp in ["<body><script>new Chart(c,{})</script>", "<body><script>window.goat.openLink('https://a.b')</script>",
                         "<body><button onclick=\"goat.openLink('https://a.b')\">x</button>"] {
            XCTAssertNil(LiveHtmlDocumentBuilder.corePage(try answer(page), for: needsApp))
        }
        XCTAssertNil(LiveHtmlDocumentBuilder.corePage(#"{"schemaVersion":1,"ok":false,"error":{"code":"too_large"}}"#, for: html))
    }

    private static let longText = "<!--" + String(repeating: "a", count: 300 * 1024) + "-->"
}

#if canImport(AppKit)
/// The Artifact screen in a window, with the model that drives it.
@MainActor
private final class ArtifactViewerHost {
    let model: ArtifactViewerModel
    private let window: NSWindow
    private let host: NSHostingView<AnyView>

    init(html: String, kind: String = "html", size: CGSize = CGSize(width: 390, height: 844)) async throws {
        let client = OnePageArtifactsClient(kind: kind, text: html)
        model = ArtifactViewerModel(
            route: ArtifactViewerRoute(machineID: "env-1", machineLabel: "Studio", artifactID: "art-1", record: client.record), client: client)
        await model.start(connected: true, connecting: false)
        host = NSHostingView(rootView: AnyView(
            ArtifactViewerView(model: model, connected: true, connecting: false, onDeleted: {}).frame(width: size.width, height: size.height)))
        window = NSWindow(contentRect: NSRect(origin: .zero, size: size), styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.animationBehavior = .none
        window.contentView = host
        window.orderFront(nil)
        host.layoutSubtreeIfNeeded()
    }

    func close() { window.close() }

    func settle() async {
        for _ in 0..<12 {
            // discipline-allow: test-fixed-sleep Lets SwiftUI lay the screen out.
            try? await Task.sleep(for: .milliseconds(25))
            host.layoutSubtreeIfNeeded()
        }
    }

    func webView() async throws -> WKWebView {
        for _ in 0..<200 {
            host.layoutSubtreeIfNeeded()
            if let web = find(WKWebView.self) { return web }
            // discipline-allow: test-fixed-sleep Bounded poll for the web view.
            try await Task.sleep(for: .milliseconds(25))
        }
        return try XCTUnwrap(find(WKWebView.self))
    }

    /// The page's answer once it is the wanted one, or its last answer after ten seconds.
    func poll(_ web: WKWebView, _ script: String, until done: (String?) -> Bool) async -> String? {
        var last: String?
        for _ in 0..<200 {
            last = (try? await web.evaluateJavaScript(script, in: nil, contentWorld: .page)) as? String
            if done(last) { return last }
            // discipline-allow: test-fixed-sleep Bounded poll for the page.
            try? await Task.sleep(for: .milliseconds(50))
        }
        return last
    }

    func find<T: NSView>(_ type: T.Type) -> T? { Self.find(type, in: host) }

    static func find<T: NSView>(_ type: T.Type, in view: NSView) -> T? {
        if let match = view as? T { return match }
        return view.subviews.lazy.compactMap { find(type, in: $0) }.first
    }

    /// Clicks down the screen, above the bottom bar with its own Source button, until `done`.
    func clickDownTheScreen(until done: () -> Bool) throws {
        for y in stride(from: CGFloat(40), to: host.bounds.height - 120, by: 12) {
            for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
                window.sendEvent(try XCTUnwrap(NSEvent.mouseEvent(
                    with: type, location: CGPoint(x: 80, y: host.bounds.height - y), modifierFlags: [],
                    timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber, context: nil,
                    eventNumber: 1, clickCount: 1, pressure: 1)))
            }
            if done() { return }
        }
    }
}

private struct OnePageArtifactsClient: GoatArtifactsClientProtocol {
    let kind: String
    let text: String

    var record: ArtifactRecord {
        ArtifactRecord(artifactId: "art-1", title: "trygoat.ai", kind: kind, latestVersion: 1, latestVersionId: "ver-1",
                       updatedAt: Date(timeIntervalSince1970: 0), createdAt: Date(timeIntervalSince1970: 0))
    }
    private var version: ArtifactVersionRecord {
        ArtifactVersionRecord(artifactId: "art-1", version: 1, versionId: "ver-1", contentSha256: "sha-1", rawBytes: text.utf8.count,
                              pinned: false, change: "Edited", createdAt: Date(timeIntervalSince1970: 0))
    }

    func listArtifacts(machineID: String) async throws -> [ArtifactRecord] { [record] }
    func getArtifact(machineID: String, artifactID: String) async throws -> ArtifactDetail { ArtifactDetail(artifact: record, versions: [version]) }
    func readArtifactText(machineID: String, artifactID: String, version number: Int) async throws -> ArtifactText {
        ArtifactText(artifact: record, version: version, text: text)
    }
    func setArtifactPinned(machineID: String, artifactID: String, version: Int, pinned: Bool) async throws -> ArtifactDetail { throw ArtifactsClientError.unavailable }
    func renameArtifact(machineID: String, artifactID: String, title: String) async throws -> ArtifactDetail { throw ArtifactsClientError.unavailable }
    func setArtifactStarred(machineID: String, artifactID: String, starred: Bool) async throws -> ArtifactDetail { throw ArtifactsClientError.unavailable }
    func deleteArtifact(machineID: String, artifactID: String, expectedVersion: Int) async throws { throw ArtifactsClientError.unavailable }
    func restoreArtifact(machineID: String, artifactID: String, version: Int, expectedVersion: Int) async throws -> ArtifactWrite { throw ArtifactsClientError.unavailable }
}
#endif
