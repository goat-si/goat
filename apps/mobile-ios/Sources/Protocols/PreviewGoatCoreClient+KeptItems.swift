import Foundation

extension PreviewGoatCoreClient {
    public func loadKeptItemOutput(threadID: String, itemID: String) async throws -> String {
        try checkForcedError()
        guard threadID == "thr-ios-scaffold", itemID == "turn-artifact-1" else {
            throw GoatCoreError.rpcFailure(message: "Kept item not found.")
        }
        return #"{"status":"ok","value":{"artifact":{"artifactId":"art_suspensionplan","title":"Suspension cutover plan","latestVersion":2}}}"#
    }
}
