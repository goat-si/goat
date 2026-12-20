import Foundation

/// The review section each thread's review opens at (RN `setReviewSelectedSectionId`,
/// `apps/mobile/src/features/review/reviewState.ts:141-147`, keyed by `scopedThreadKey` = `<environmentId>:<threadId>`).
/// The feed's diff stat writes it before opening `ThreadReview`; the review screen reads it when it opens.
@MainActor
public final class ThreadReviewSelection {
    public static let shared = ThreadReviewSelection()
    private var sectionIDByThread: [String: String] = [:]

    private static func key(_ thread: GoatThreadRef) -> String { "\(thread.environmentId):\(thread.threadId)" }

    public func select(sectionID: String?, for thread: GoatThreadRef) {
        sectionIDByThread[Self.key(thread)] = sectionID
    }

    public func selectedSectionID(for thread: GoatThreadRef) -> String? {
        sectionIDByThread[Self.key(thread)]
    }
}
