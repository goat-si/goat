import Foundation

// Synthetic scenario from apps/mobile/src/testing/memorySuggestionsFixture.ts:33-69,170-187.
final class PreviewLegacyMemorySuggestionBacking: @unchecked Sendable {
    private let lock = NSLock()
    private let environment = "synthetic-selected-tunnel"
    private let space = "00000000-0000-4000-8000-000000000001"
    private var item: GoatCoreLegacyMemorySuggestion? = .init(
        suggestionId: "00000000-0000-4000-8000-000000000115",
        origin: .init(environmentId: "hub", threadId: "synthetic-source-thread"), scope: .user,
        lineageComplete: false, reason: .threadLineageIncomplete, state: .pending,
        expiresAt: 1795627276285, text: "Synthetic words to review")

    private func validate(environmentID: String, spaceID: String) throws {
        guard environmentID == environment, spaceID == space else { throw GoatCoreLegacyMemoryError(code: .unavailable) }
    }
    func list(environmentID: String, spaceID: String) throws -> [GoatCoreLegacyMemorySuggestion] {
        try lock.withLock {
            try validate(environmentID: environmentID, spaceID: spaceID)
            return item.map { [$0] } ?? []
        }
    }
    func accept(environmentID: String, spaceID: String, suggestionID: String) throws -> GoatCoreLegacyMemorySuggestionAcceptResult {
        try lock.withLock {
            try validate(environmentID: environmentID, spaceID: spaceID)
            guard let previous = item, previous.suggestionId == suggestionID else { throw GoatCoreLegacyMemoryError(code: .notFound) }
            item = .init(suggestionId: previous.suggestionId, origin: previous.origin, scope: previous.scope,
                lineageComplete: previous.lineageComplete, reason: previous.reason, state: .accepting,
                expiresAt: previous.expiresAt, text: previous.text)
            return .init(status: .pending)
        }
    }
    func discardIfMatching(memoryID: String) {
        lock.withLock { if item?.suggestionId == memoryID { item = nil } }
    }
    func dismiss(environmentID: String, spaceID: String, suggestionID: String) throws {
        try lock.withLock {
            try validate(environmentID: environmentID, spaceID: spaceID)
            guard item?.suggestionId == suggestionID else { throw GoatCoreLegacyMemoryError(code: .notFound) }
            item = nil
        }
    }
}
