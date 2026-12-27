import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 33, lane 10: pictures that were loading when the connection went away.
@MainActor
final class Build33PictureRecoveryTests: XCTestCase {
    private let thread = GoatThreadRef(environmentId: "env-1", threadId: "thr-1")
    private let picture = ThreadMessageAttachment(id: "p", kind: .image, name: "p.png", mimeType: "image/png", sizeBytes: 3)

    /// Answers per call. A call without an answer hangs until it is cancelled.
    private final class Loader: SentAttachmentLoading, @unchecked Sendable {
        private let lock = NSLock()
        private var answers: [Result<Data, any Error>?]
        private var storedCalls = 0
        init(_ answers: [Result<Data, any Error>?]) { self.answers = answers }
        var calls: Int { lock.withLock { storedCalls } }

        func loadSentAttachment(thread: GoatThreadRef, attachment: ThreadMessageAttachment) async throws -> Data {
            let answer = lock.withLock { () -> Result<Data, any Error>? in
                storedCalls += 1
                return answers.count > 1 ? answers.removeFirst() : answers[0]
            }
            if let answer { return try answer.get() }
            try await Task.sleep(for: .seconds(600))  // discipline-allow: test-fixed-sleep hangs until it is cancelled, never waited for
            throw CancellationError()
        }
    }

    private static let gone: Result<Data, any Error> = .failure(GoatCoreError.environmentOffline(environmentID: "env-1"))
    private static let broken: Result<Data, any Error> = .failure(GoatCoreError.rpcFailure(message: "Could not load attachment (HTTP 404)."))
    private static let bytes = Data([1, 2, 3])

    private func follow(_ model: SentAttachmentImageModel, _ loader: Loader, on connection: String?, retry: Int = 0) async {
        await model.follow(loader: loader, thread: thread, attachment: picture, connection: connection, retry: retry)
    }

    func testAPictureThatFailedLoadsOnTheNewConnection() async {
        let loader = Loader([Self.gone, .success(Self.bytes)]), model = SentAttachmentImageModel()
        await follow(model, loader, on: "a")
        XCTAssertEqual(model.state, .failed)
        await follow(model, loader, on: "b")
        XCTAssertEqual(model.state, .loaded(Self.bytes))
        await follow(model, loader, on: "c")
        XCTAssertEqual(loader.calls, 2, "A picture that is there is not read again")
    }

    /// Both tiles of the incident waited for one download that hung on the dead connection.
    func testAHangingDownloadIsReplacedForEverybodyWhoWaits() async {
        let loader = Loader([nil, .success(Self.bytes)]), cache = SentAttachmentByteCache(diskDirectory: nil)
        let tile = SentAttachmentImageModel(cache: cache), other = SentAttachmentImageModel(cache: cache)
        let first = Task { await follow(tile, loader, on: "a") }
        await eventually("The download hangs") { loader.calls == 1 }
        let second = Task { await follow(other, loader, on: "a") }
        await eventually("The other tile waits too") { other.state == .loading }
        try? await Task.sleep(for: .milliseconds(100))  // discipline-allow: test-fixed-sleep the tile joins the download right after
        await follow(tile, loader, on: "b")
        XCTAssertEqual(tile.state, .loaded(Self.bytes))
        await first.value
        await second.value
        XCTAssertEqual(other.state, .loaded(Self.bytes))
        XCTAssertEqual(loader.calls, 2)
    }

    func testABrokenPictureStopsTryingUntilThePersonAsks() async {
        let loader = Loader([Self.broken]), model = SentAttachmentImageModel()
        for connection in 0..<10 { await follow(model, loader, on: "\(connection)") }
        XCTAssertEqual(loader.calls, 1 + SentAttachmentReloads.limit)
        XCTAssertEqual(model.state, .failed, "It says so and offers Retry")
        await follow(model, loader, on: "9", retry: 1)
        XCTAssertEqual(loader.calls, 2 + SentAttachmentReloads.limit)
        await follow(model, loader, on: "10", retry: 1)
        XCTAssertEqual(loader.calls, 3 + SentAttachmentReloads.limit, "Retry starts the count again")
    }

    /// A connection that comes and goes says nothing about the file.
    func testAPictureLostToTheConnectionKeepsTrying() async {
        let late: Result<Data, any Error> = .failure(GoatCoreError.rpcFailure(message: "RPC 'create_asset_url' timed out after 30000ms"))
        for failure in [Self.gone, late] {
            let loader = Loader(Array(repeating: failure, count: 8) + [.success(Self.bytes)]), model = SentAttachmentImageModel()
            for connection in 0..<9 { await follow(model, loader, on: "\(connection)") }
            XCTAssertEqual(model.state, .loaded(Self.bytes))
        }
    }

    /// The screen names the connection it reads pictures on, and keeps the name while the machine is away.
    func testTheThreadTellsItsPicturesAboutANewConnection() async throws {
        let host = try await SlowNetHost()
        host.bridge.setLog(SlowNetHost.messages(1...2))
        let vm = host.screen()
        await vm.load()
        XCTAssertEqual(vm.opening.liveSocketID, host.socketID)
        host.client.lock.withLock { _ = host.client.socketIDByEnv.removeValue(forKey: "env-1") }
        vm.syncSocketStatus()
        XCTAssertEqual(vm.opening.liveSocketID, host.socketID)
        host.client.lock.withLock { host.client.socketIDByEnv["env-1"] = "sock-new" }
        vm.syncSocketStatus()
        XCTAssertEqual(vm.opening.liveSocketID, "sock-new")
    }

    #if canImport(AppKit) && !targetEnvironment(macCatalyst)
    private struct Screen: View {
        let picture: ThreadMessageAttachment
        let thread: GoatThreadRef
        let loader: (any SentAttachmentLoading)?
        let connection: String?
        var body: some View {
            VStack {
                ThreadMessageAttachmentsView(attachments: [picture], threadRef: thread)
                WorkItemImageThumbnail(
                    image: .attachment(ThreadScreenCellImage(attachmentID: "shot", mimeType: "image/png", byteLen: 3)),
                    loader: loader, threadRef: thread, height: 84
                )
            }
            .frame(width: 320, height: 480)
            .environment(\.sentAttachmentLoader, loader)
            .environment(\.sentAttachmentConnection, connection)
        }
    }

    /// The views themselves: drawn while the computer is away, then with a connection that fails, then with one that works.
    func testTheTilesFollowTheConnection() async {
        let loader = Loader([Self.gone])
        func screen(_ loader: (any SentAttachmentLoading)?, _ connection: String?) -> Screen {
            Screen(picture: picture, thread: thread, loader: loader, connection: connection)
        }
        let view = NSHostingView(rootView: screen(nil, nil))
        let window = NSWindow(contentRect: CGRect(x: 0, y: 0, width: 320, height: 480), styleMask: .borderless, backing: .buffered, defer: false)
        window.contentView = view
        view.layoutSubtreeIfNeeded()
        XCTAssertEqual(loader.calls, 0)
        view.rootView = screen(loader, "a")
        view.layoutSubtreeIfNeeded()
        await eventually("Both load once there is a loader") { loader.calls == 2 }
        view.rootView = screen(loader, "b")
        view.layoutSubtreeIfNeeded()
        await eventually("Both load again on the new connection") { loader.calls == 4 }
        window.contentView = nil
    }
    #endif
}
