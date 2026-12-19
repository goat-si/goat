import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class I08SentMediaTests: XCTestCase {
    let thread = GoatThreadRef(environmentId: "macbookpro2", threadId: "thr-ci-nightly")

    func testNightlyAttachmentsOpenWithRegisteredLoaderOnly() async throws {
        let client: any GoatCoreClientProtocol = PreviewGoatCoreClient()
        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)
        let detail = try await client.loadThreadDetail(threadID: thread.threadId, machineID: nil)
        let thread = GoatThreadRef(environmentId: detail.summary.machineID, threadId: detail.summary.id)
        let attachments = try XCTUnwrap(detail.messages.first { !$0.attachments.isEmpty }).attachments
        let entries = ThreadMessageAttachmentsView.entries(for: attachments, navigator: workspace.navigator, threadRef: thread)
        XCTAssertEqual(entries.compactMap(\.tapRoute).count, 2)
        let loader = try XCTUnwrap(client as? any SentAttachmentLoading)
        for entry in entries {
            XCTAssertTrue(workspace.navigator.registry.canDraw(try XCTUnwrap(entry.tapRoute)))
            let bytes = try await loader.loadSentAttachment(thread: thread, attachment: entry.attachment)
            XCTAssertTrue(bytes.starts(with: entry.attachment.kind == .image ? [137,80,78,71] : Array("%PDF".utf8)))
        }
        let missing = WorkspaceViewModel(client: UnconfiguredGoatCoreClient(), identity: .preview)
        GoatAppDestinations.register(into: missing.navigator.registry, workspace: missing)
        XCTAssertFalse(missing.navigator.canOpen(.threadAttachment))
    }

    func testCancellationDuringImageLoadDoesNotOfferRetry() async {
        struct Cancelled: SentAttachmentLoading {
            func loadSentAttachment(thread: GoatThreadRef, attachment: ThreadMessageAttachment) async throws -> Data {
                throw URLError(.cancelled)
            }
        }
        let model = SentAttachmentImageModel()
        let image = ThreadMessageAttachment(id: "a", kind: .image, name: "image.png", mimeType: "image/png", sizeBytes: 50)
        await model.load(loader: Cancelled(), thread: thread, attachment: image)
        XCTAssertEqual(model.state, .idle)
    }

    func testRejectsEscapedDotAndControlSegments() {
        for path in ["/api/assets/t/%2E%2e", "/api/assets/t/%00", "/api/assets/t/%0Aname", "/api/assets/%2e/file"] {
            XCTAssertFalse(LiveGoatCoreClient.isSentAttachmentAssetPath(path))
        }
    }
}
