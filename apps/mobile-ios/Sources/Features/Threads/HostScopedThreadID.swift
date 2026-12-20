import Foundation

/// Canonical host-scoped thread identifier (`<environmentID>::<threadID>`), mirroring
/// Android `HostScopedThreadId.kt` so identical raw thread IDs across different paired
/// machines never collide in lists, navigation state, or detail caches.
public enum HostScopedThreadID {
    public static let separator = "::"

    public struct Components: Sendable, Equatable, Hashable {
        public let environmentID: String
        public let threadID: String

        public init(environmentID: String, threadID: String) {
            self.environmentID = environmentID
            self.threadID = threadID
        }
    }

    public static func format(environmentID: String, threadID: String) -> String {
        let env = environmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        let raw = rawThreadID(from: threadID)
        guard !env.isEmpty else { return raw }
        return "\(env)\(separator)\(raw)"
    }

    public static func parse(_ value: String) -> Components? {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let range = trimmed.range(of: separator) else { return nil }
        let env = String(trimmed[..<range.lowerBound]).trimmingCharacters(in: .whitespacesAndNewlines)
        let thread = String(trimmed[range.upperBound...]).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !env.isEmpty, !thread.isEmpty else { return nil }
        return Components(environmentID: env, threadID: thread)
    }

    public static func environmentID(from value: String) -> String? {
        parse(value)?.environmentID
    }

    public static func rawThreadID(from value: String) -> String {
        if let parsed = parse(value) {
            return parsed.threadID
        }
        return value.trimmingCharacters(in: .whitespacesAndNewlines)
    }
}
