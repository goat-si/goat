import Foundation

// packages/contracts/src/memorySuggestions.ts:7-43.
public struct GoatCoreLegacyMemorySuggestion: Codable, Equatable, Sendable {
    public enum State: String, Codable, Sendable { case pending, accepting }
    public let suggestionId: String
    public let origin: GoatCoreLegacyMemoryThreadRef
    public let scope: GoatCoreLegacyMemoryScope
    public let lineageComplete: Bool
    public let reason: GoatCoreLegacyMemoryError.Code
    public let state: State
    public let expiresAt: Int64
    public let text: String
    public init(suggestionId: String, origin: GoatCoreLegacyMemoryThreadRef, scope: GoatCoreLegacyMemoryScope,
                lineageComplete: Bool, reason: GoatCoreLegacyMemoryError.Code, state: State, expiresAt: Int64, text: String) {
        self.suggestionId = suggestionId; self.origin = origin; self.scope = scope; self.lineageComplete = lineageComplete
        self.reason = reason; self.state = state; self.expiresAt = expiresAt; self.text = text
    }
}
public struct GoatCoreLegacyMemorySuggestionAcceptResult: Codable, Equatable, Sendable {
    public enum Status: String, Codable, Sendable { case accepted, pending, refused }
    public let status: Status
    public let reason: GoatCoreLegacyMemoryError.Code?
    public init(status: Status, reason: GoatCoreLegacyMemoryError.Code? = nil) { self.status = status; self.reason = reason }
    private enum CodingKeys: String, CodingKey { case status, reason }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        status = try container.decode(Status.self, forKey: .status)
        reason = try container.decodeIfPresent(GoatCoreLegacyMemoryError.Code.self, forKey: .reason)
        guard (status == .refused) == (reason != nil) else {
            throw DecodingError.dataCorruptedError(forKey: .status, in: container, debugDescription: "Invalid suggestion response")
        }
    }
    public func encode(to encoder: any Encoder) throws {
        guard (status == .refused) == (reason != nil) else {
            throw EncodingError.invalidValue(status, .init(codingPath: encoder.codingPath, debugDescription: "Invalid suggestion response"))
        }
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(status, forKey: .status); try container.encodeIfPresent(reason, forKey: .reason)
    }
}
