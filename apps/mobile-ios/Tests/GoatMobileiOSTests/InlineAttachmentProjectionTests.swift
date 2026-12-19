import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class InlineAttachmentProjectionTests: XCTestCase {
    func testMessageContextProjectsReferencedAttachmentIDs() throws {
        let json = #"""
        {"lines":[{"type":"user_message","id":"u1","text":"[file](goat-context://v1/file/ctx-file) ![image](goat-context://v1/image/ctx-img)","context":{"records":[{"contextId":"ctx-file","attachmentId":"file-1"},{"contextId":"ctx-img","attachmentId":"image-1"},{"contextId":"unused","attachmentId":"file-2"}]}},{"type":"user_message","id":"u2","text":"no references","context":{"records":[{"contextId":"ctx-file","attachmentId":"other"}]}}]}
        """#
        let messages = LiveGoatCoreClientProjections.projectThreadPage(json: json, activeMarkdownOverride: nil).messages
        XCTAssertEqual(messages.count, 2)
        func ids(_ item: ThreadMessageItem) -> Set<String>? {
            Mirror(reflecting: item).children.first { $0.label == "inlineAttachmentIDs" }?.value as? Set<String>
        }
        let first = try XCTUnwrap(messages.first)
        XCTAssertEqual(ids(first), Set(["file-1", "image-1"]))
        XCTAssertEqual(ids(first.replacing(body: "updated")), Set(["file-1", "image-1"]))
        XCTAssertEqual(ids(messages[1]), Set<String>())
        let feed = try XCTUnwrap(LiveGoatCoreClientFeedProjection.projectFeedSource(json: json, messages: [], isStreamingActive: false))
        let feedItems = feed.entries.compactMap { entry -> ThreadMessageItem? in
            guard case .message(let message) = entry else { return nil }
            return message.item
        }
        XCTAssertEqual(feedItems.count, 2)
        XCTAssertEqual(ids(try XCTUnwrap(feedItems.first)), Set(["file-1", "image-1"]))
        XCTAssertEqual(ids(feedItems[1]), Set<String>())
    }
}
