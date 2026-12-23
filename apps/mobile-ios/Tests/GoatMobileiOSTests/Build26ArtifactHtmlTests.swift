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

    /// JUN's 317 KB page lost its script at 256 KiB, so the script never ran.
    func testAScriptAfter260KiBRuns() async throws {
        let html = Self.page(body: "<main id=\"scene\"></main>" + Self.filler(265 * 1024),
                             script: "document.getElementById('scene').textContent='drawn';window.tail='ran';", total: 320 * 1024)
        XCTAssertEqual(html.utf8.count, 320 * 1024)
        let viewer = try await ArtifactViewerHost(html: html)
        defer { viewer.close() }
        let web = try await viewer.webView()
        let tail = await viewer.poll(web, "window.tail", until: { $0 == "ran" })
        XCTAssertEqual(tail, "ran")
        let scene = await viewer.poll(web, "document.getElementById('scene').textContent", until: { $0 == "drawn" })
        XCTAssertEqual(scene, "drawn")
    }

    /// The page fills the viewer edge to edge, and what sticks stays on screen while it scrolls.
    func testAPageFillsTheViewerAndKeepsStickyScenes() async throws {
        let viewer = try await ArtifactViewerHost(html: Self.stickyPage, size: CGSize(width: 390, height: 1_000))
        defer { viewer.close() }
        let web = try await viewer.webView()
        _ = await viewer.poll(web, "window.tail", until: { $0 == "ran" })
        await viewer.settle()
        XCTAssertEqual(web.frame.width, 390, accuracy: 1, "no card and no padding beside the page")
        XCTAssertGreaterThan(web.frame.height, 700, "no 640 pt cap")
        XCTAssertNil(web.enclosingSwiftUIScrollView, "the page scrolls itself")
        let padding = await viewer.poll(web, "getComputedStyle(document.body).padding", until: { $0 == "0px" })
        XCTAssertEqual(padding, "0px")
        let edge = await viewer.poll(web, "String(document.getElementById('hero').getBoundingClientRect().left)", until: { $0 == "0" })
        XCTAssertEqual(edge, "0")
        let pinned = await viewer.poll(
            web, "(window.scrollTo(0,1200),String(window.scrollY)+':'+Math.round(document.getElementById('pin').getBoundingClientRect().top))",
            until: { $0 == "1200:0" })
        XCTAssertEqual(pinned, "1200:0")
    }

    /// The page is a document of its own, as on the web: its body keeps its attributes and its load events fire.
    func testAPageKeepsItsBodyAndItsLoadEvents() async throws {
        let html = """
        <!doctype html><html lang="ko" class="site"><head><style>body.night{display:grid}</style></head><body class="night"><p>Hi</p>
        <script>document.addEventListener('DOMContentLoaded',function(){window.tail=[document.documentElement.lang,
        document.documentElement.classList.contains('site'),document.body.className,getComputedStyle(document.body).display].join()})</script></body></html>
        """
        let viewer = try await ArtifactViewerHost(html: html)
        defer { viewer.close() }
        let web = try await viewer.webView()
        let tail = await viewer.poll(web, "window.tail", until: { $0 != nil })
        XCTAssertEqual(tail, "ko,true,night,grid")
    }

    /// More than an artifact holds is not drawn at all, and the source is one tap away.
    func testMoreThanOneMiBIsNeverCutAndOffersItsSource() async throws {
        let html = Self.page(body: Self.filler(1_048_000), script: "window.tail='ran';", total: 1_048_577)
        let viewer = try await ArtifactViewerHost(html: html)
        defer { viewer.close() }
        await viewer.settle()
        XCTAssertNil(viewer.find(WKWebView.self), "half a page must not be shown as the page")
        XCTAssertFalse(viewer.model.showSource)
        XCTAssertTrue(viewer.press("live-html-show-source"))
        XCTAssertTrue(viewer.model.showSource)
    }

    func testAFullMiBStillPreviews() async throws {
        let html = Self.page(body: Self.filler(1_048_000), script: "window.tail='ran';", total: 1_048_576)
        XCTAssertEqual(html.utf8.count, 1_048_576)
        let viewer = try await ArtifactViewerHost(html: html)
        defer { viewer.close() }
        let web = try await viewer.webView()
        let tail = await viewer.poll(web, "window.tail", until: { $0 == "ran" })
        XCTAssertEqual(tail, "ran")
    }

    // MARK: - Pages

    static let stickyPage = """
    <!doctype html><html><head><style>*{margin:0}#hero{height:200px;background:#123}.scene{height:3000px}
    #pin{position:sticky;top:0;height:100px}</style></head><body><div id="hero"></div>
    <section class="scene"><div id="pin">stay</div></section><script>window.tail='ran'</script></body></html>
    """

    /// Text that no parser step changes, in a comment like the data of an inlined picture.
    static func filler(_ bytes: Int) -> String { "<!--" + String(repeating: "a", count: bytes - 7) + "-->" }

    /// A page of exactly `total` bytes whose script comes last.
    static func page(body: String, script: String, total: Int) -> String {
        let head = "<!doctype html><html><head><title>t</title></head><body>" + body + "<script>" + script + "//"
        let tail = "\n</script></body></html>"
        return head + String(repeating: "x", count: total - head.utf8.count - tail.utf8.count) + tail
    }
    #endif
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

    private static func find<T: NSView>(_ type: T.Type, in view: NSView) -> T? {
        if let match = view as? T { return match }
        return view.subviews.lazy.compactMap { find(type, in: $0) }.first
    }

    /// Presses the control VoiceOver finds under this identifier.
    func press(_ identifier: String) -> Bool {
        func search(_ element: Any, depth: Int) -> Bool {
            guard depth < 60, let node = element as? any NSAccessibilityProtocol else { return false }
            if node.accessibilityIdentifier() == identifier { return node.accessibilityPerformPress() }
            return (node.accessibilityChildren() ?? []).contains { search($0, depth: depth + 1) }
        }
        return search(host, depth: 0)
    }
}

private extension NSView {
    var enclosingSwiftUIScrollView: NSScrollView? {
        var view = superview
        while let candidate = view {
            if let scroll = candidate as? NSScrollView { return scroll }
            view = candidate.superview
        }
        return nil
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
