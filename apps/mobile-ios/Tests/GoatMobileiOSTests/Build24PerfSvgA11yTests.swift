import Observation
import SwiftUI
import XCTest
#if canImport(AppKit)
import AppKit
#endif
@testable import GoatMobileiOSCore

/// Build 24 lane L6: work the thread screen skips, the decision list without a dead request, remote SVGs without scripts,
/// and the words and sizes of thread rows.
@MainActor
final class Build24PerfSvgA11yTests: XCTestCase {
    private static let env = "env-b24"

    override func tearDown() async throws {
        GoatL10n.setActiveLocale(Locale(identifier: "en"))
        try await super.tearDown()
    }

    // MARK: - PERF-06 Reads, switches and the header


    func testAFailedHeaderLoadIsRetriedOncePerIntervalAndNeverForgotten() async throws {
        let live = try await connectedClient()
        let chrome = ThreadChromeViewModel(threadID: "\(Self.env)::thr-parent", client: FailingChromeClient(live.client))
        chrome.syncReadiness()
        await chrome.load()
        XCTAssertNotNil(chrome.lastLoadError)
        let sync = ThreadChromeWorkspaceSync(retryInterval: .milliseconds(300))
        for _ in 0..<5 { await sync.workspaceChanged(chrome: chrome, client: live.client) }
        XCTAssertEqual(chrome.readiness.retry, 1)
        await waitUntil { chrome.readiness.retry == 2 }
        XCTAssertEqual(chrome.readiness.retry, 2, "the changes inside the interval still count")
    }

    func testAnotherThreadsEventNeverRetriesAFailedHeader() async throws {
        let live = try await connectedClient()
        let threadID = "\(Self.env)::thr-parent"
        let chrome = ThreadChromeViewModel(threadID: threadID, client: FailingChromeClient(live.client))
        let detail = ThreadDetailViewModel(threadID: threadID, client: live.client)
        chrome.syncReadiness()
        await chrome.load()
        let sync = ThreadChromeWorkspaceSync(retryInterval: .seconds(60))
        defer { sync.stop() }
        func event(_ raw: String) -> [AnyHashable: Any] {
            ["threadId": "\(Self.env)::\(raw)", "rawThreadId": raw, "environmentId": Self.env]
        }
        await sync.threadChanged(event("thr-elsewhere"), chrome: chrome, viewModel: detail)
        XCTAssertEqual(chrome.readiness.retry, 0)
        for _ in 0..<3 { await sync.threadChanged(event("thr-parent"), chrome: chrome, viewModel: detail) }
        XCTAssertEqual(chrome.readiness.retry, 1, "this thread's events share the retry limit")
    }

    // MARK: - PERF-10 Data image identity

    func testARefusedDataURLIsNeverHashed() {
        let before = ThreadDataImageDigests.shared.hashCount
        _ = ThreadMarkdownImage(alt: "", source: "data:image/png;base64," + String(repeating: "A", count: ThreadDataImage.maxSourceLength))
        _ = ThreadMarkdownImage(alt: "", source: "data:text/html;base64,PGI+")
        XCTAssertEqual(ThreadDataImageDigests.shared.hashCount, before)
    }

    // MARK: - RM-22 Download bounds

    func testARemoteSVGDownloadIsBoundedAndChecked() async throws {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.protocolClasses = [SVGServer.self]
        let session = URLSession(configuration: configuration)
        defer { session.invalidateAndCancel() }
        func get(_ path: String) async throws -> Data {
            let url = try XCTUnwrap(URL(string: "https://svg.test/\(path)"))
            return try await ThreadRemoteSVG.download(url, session: session, limit: 64)
        }
        let good = try await get("good.svg")
        XCTAssertEqual(String(decoding: good, as: UTF8.self), SVGServer.svg)
        for bad in ["missing.svg", "page.svg", "large.svg"] {
            do {
                _ = try await get(bad)
                XCTFail("\(bad) was accepted")
            } catch {}
        }
        XCTAssertFalse(ThreadRemoteSVG.matches(try XCTUnwrap(URL(string: "file:///tmp/a.svg"))))
        XCTAssertFalse(ThreadSafeSVG.makeConfiguration().defaultWebpagePreferences.allowsContentJavaScript)
    }








    // MARK: - Fixtures

    private static func source(_ path: String) throws -> String {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        return try String(contentsOf: root.appendingPathComponent("Sources/" + path), encoding: .utf8)
    }

    private func waitUntil(_ condition: () -> Bool, seconds: Double = 10) async {
        let deadline = Date().addingTimeInterval(seconds)
        while !condition(), Date() < deadline {
            try? await Task.sleep(for: .milliseconds(20))  // discipline-allow: test-fixed-sleep bounded poll
        }
    }


    private struct Live {
        let client: LiveGoatCoreClient
        let bridge: FakeNativeClientBridge
        let socket: String
    }


    private func connectedClient() async throws -> Live {
        let bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { method, params in
            guard method == "read_page" else { return (true, "{}", nil) }
            guard params.contains("thr-child") else {
                return (true, #"{"type":"page","threadId":"thr-parent","hasMore":false,"lines":[]}"#, nil)
            }
            return (true, #"{"type":"page","threadId":"thr-child","hasMore":false,"lines":[{"type":"request.opened","seq":1,"requestId":"appr-child","kind":"approval","summary":"Run swift test"}]}"#, nil)
        }
        let store = NativePairedMachineStore(backend: InMemoryKeychainBackend())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.env, nodeID: "node-b24-123456789012345678", displayName: "Studio",
                remoteNoisePubB64: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=", relays: ["wss://relay.invalid"],
                direct: [], hostAddress: "wss://relay.invalid", routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
        ])
        store.saveActiveMachineID(Self.env)
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        let socket = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: Self.env, socketID: socket, state: "connected", detail: nil)], hasMore: false
        ))
        await client.waitForDrainIdle()
        return Live(client: client, bridge: bridge, socket: socket)
    }
}

/// The live client with a header that never loads.
private final class FailingChromeClient: GoatCoreClientForwarding, @unchecked Sendable {
    let live: LiveGoatCoreClient
    init(_ live: LiveGoatCoreClient) { self.live = live }
    var readyForwardingTarget: (any GoatCoreClientProtocol)? { live }
    func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { live }
    func loadThreadChrome(threadID: String) async throws -> ThreadChromeSnapshot { throw GoatCoreError.rpcFailure(message: "offline") }
}

/// Serves an SVG, an HTML page, a missing file and a large SVG that declares no length.
private final class SVGServer: URLProtocol, @unchecked Sendable {
    static let svg = "<svg xmlns='http://www.w3.org/2000/svg'/>"
    override class func canInit(with request: URLRequest) -> Bool { request.url?.host == "svg.test" }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func stopLoading() {}
    override func startLoading() {
        guard let url = request.url else { return }
        let body = switch url.lastPathComponent {
        case "page.svg": "<html><script>alert(1)</script></html>"
        case "large.svg": Self.svg + String(repeating: " ", count: 4096)
        default: Self.svg
        }
        let status = url.lastPathComponent == "missing.svg" ? 404 : 200
        guard let response = HTTPURLResponse(url: url, statusCode: status, httpVersion: nil, headerFields: nil) else { return }
        client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
        client?.urlProtocol(self, didLoad: Data(body.utf8))
        client?.urlProtocolDidFinishLoading(self)
    }
}
