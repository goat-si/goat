import Foundation

extension MobileBotForwarding {
    public func goatBotMarkBriefingRead(botID: String, briefingID: String) async throws {
        try await mobileLiveClient(self).goatBotMarkBriefingRead(botID: botID, briefingID: briefingID)
    }
}
