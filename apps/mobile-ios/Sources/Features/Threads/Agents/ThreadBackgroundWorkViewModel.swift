import Foundation
import Observation

enum ThreadBackgroundWorkState: Equatable { case loading, empty, loaded, failed(String) }

@MainActor @Observable
final class ThreadBackgroundWorkViewModel {
    let environmentID: String
    let threadID: String
    private let client: any GoatCoreClientProtocol
    var state: ThreadBackgroundWorkState = .loading
    var work: ThreadBackgroundWork?
    var retryID = 0

    init(environmentID: String, threadID: String, client: any GoatCoreClientProtocol) {
        self.environmentID = environmentID; self.threadID = threadID; self.client = client
    }
    func receive(_ value: ThreadBackgroundWork) {
        work = value
        state = value.items.isEmpty ? .empty : .loaded
    }
    func prepareRetry() { state = .loading; retryID += 1 }
    func listen() async {
        do {
            for try await value in client.subscribeThreadBackgroundWork(environmentID: environmentID, threadID: threadID) {
                if Task.isCancelled { return }
                receive(value)
            }
            if !Task.isCancelled, case .loading = state { state = .failed(GoatL10n.sourceText("The background work stream ended before a value arrived.")) }
        } catch {
            if !Task.isCancelled { state = .failed(error.localizedDescription) }
        }
    }
}
