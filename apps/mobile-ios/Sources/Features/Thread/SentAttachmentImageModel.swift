import Foundation
import Observation
import SwiftUI

public protocol SentAttachmentLoading: Sendable {
    func loadSentAttachment(thread: GoatThreadRef, attachment: ThreadMessageAttachment) async throws -> Data
}

private struct SentAttachmentLoaderKey: EnvironmentKey {
    static let defaultValue: (any SentAttachmentLoading)? = nil
}

public extension EnvironmentValues {
    var sentAttachmentLoader: (any SentAttachmentLoading)? {
        get { self[SentAttachmentLoaderKey.self] }
        set { self[SentAttachmentLoaderKey.self] = newValue }
    }
}

@MainActor @Observable
final class SentAttachmentImageModel {
    enum State: Equatable { case idle, loading, failed, loaded(Data) }
    private(set) var state: State = .idle
    private var generation = 0

    func load(loader: any SentAttachmentLoading, thread: GoatThreadRef, attachment: ThreadMessageAttachment) async {
        generation += 1
        let current = generation
        state = .loading
        do {
            let data = try await loader.loadSentAttachment(thread: thread, attachment: attachment)
            guard current == generation else { return }
            state = Task.isCancelled ? .idle : .loaded(data)
        } catch {
            guard current == generation else { return }
            state = Task.isCancelled || error is CancellationError || (error as? URLError)?.code == .cancelled ? .idle : .failed
        }
    }
}
