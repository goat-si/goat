import CryptoKit
import Foundation

/// The steps without a definite answer. They outlive the page, so a step that is tried after the page was closed uses its old request id.
/// A start also outlives the app, because it can cost money.
@MainActor
final class CloudAgentsHeldSteps {
    struct Step {
        let requestID: String
        /// The shared core's word for it.
        var outcome: String
        var sentAt: UInt64
    }

    struct Start: Codable, Equatable {
        /// Tells whether a new start is the same one. The text of the task is not kept.
        let print: String
        let requestID: String
        /// The shared core's word for it.
        var outcome: String
    }

    static let shared = CloudAgentsHeldSteps(defaults: .standard)
    /// By computer and session, then by step.
    var steps: [String: [String: Step]] = [:]
    private var starts: [String: Start] = [:]
    private let defaults: UserDefaults?

    init(defaults: UserDefaults? = nil) {
        self.defaults = defaults
    }

    /// The one start of a computer without a definite answer. It is given up when an answer comes or when the person starts another one.
    func start(of environmentID: String) -> Start? {
        starts[environmentID] ?? defaults?.data(forKey: Self.key(environmentID)).flatMap { try? JSONDecoder().decode(Start.self, from: $0) }
    }

    func hold(_ start: Start?, of environmentID: String) {
        starts[environmentID] = start
        defaults?.set(start.flatMap { try? JSONEncoder().encode($0) }, forKey: Self.key(environmentID))
    }

    private static func key(_ environmentID: String) -> String { "cloudAgents.openStart." + environmentID }

    static func print(of request: String) -> String {
        SHA256.hash(data: Data(request.utf8)).map { String(format: "%02x", $0) }.joined()
    }
}
