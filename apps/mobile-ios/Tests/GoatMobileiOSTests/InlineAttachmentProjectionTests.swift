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
            item.inlineAttachmentIDs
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
    func testCompletedItemAndClosedFence() throws {
        let json = #"""
        {"lines":[{"type":"item.completed","item":{"type":"user_message","id":"u3","text":"[file](t3-context://v1/file/yes)\n```\n[hidden](goat-context://v1/file/no)\n```","context":{"records":[{"contextId":"yes","attachmentId":"file-yes"},{"contextId":"no","attachmentId":"file-no"}]}}}]}
        """#
        let page = LiveGoatCoreClientProjections.projectThreadPage(json: json, activeMarkdownOverride: nil).messages
        let message = try XCTUnwrap(page.first)
        XCTAssertEqual(message.inlineAttachmentIDs, ["file-yes"])
        let dated = message.withFeedDates(createdAt: Date(), updatedAt: Date())
        XCTAssertEqual(dated.inlineAttachmentIDs, ["file-yes"])
        let feed = try XCTUnwrap(LiveGoatCoreClientFeedProjection.projectFeedSource(json: json, messages: [], isStreamingActive: false))
        guard case .message(let feedMessage) = try XCTUnwrap(feed.entries.first) else { return XCTFail("Expected message") }
        XCTAssertEqual(feedMessage.item.inlineAttachmentIDs, ["file-yes"])
    }

}
