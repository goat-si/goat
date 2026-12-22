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

    /// What a byte scan can say about an id without Foundation's trimming and searching. List projections parse tens
    /// of thousands of ids per pass, so the ordinary id must cost one short scan.
    enum ByteScan {
        /// No `::` and no outer whitespace: the id is already the raw id.
        case unscoped
        /// Both parts are non-empty and need no trimming.
        case scoped(environmentEnd: Int, threadStart: Int)
        /// Outer whitespace, an empty part, non-ASCII next to a boundary, or non-contiguous storage.
        case needsFullParse
    }

    private static func isPlainBoundary(_ byte: UInt8) -> Bool { byte > 0x20 && byte < 0x7F }

    static func scan(_ value: String) -> ByteScan {
        value.utf8.withContiguousStorageIfAvailable { bytes -> ByteScan in
            guard let first = bytes.first, let last = bytes.last,
                  isPlainBoundary(first), isPlainBoundary(last) else { return .needsFullParse }
            let colon = UInt8(ascii: ":")
            var index = 0
            while index + 1 < bytes.count {
                guard bytes[index] == colon, bytes[index + 1] == colon else {
                    index += 1
                    continue
                }
                let threadStart = index + 2
                guard index > 0, threadStart < bytes.count,
                      isPlainBoundary(bytes[index - 1]), isPlainBoundary(bytes[threadStart]) else { return .needsFullParse }
                return .scoped(environmentEnd: index, threadStart: threadStart)
            }
            return .unscoped
        } ?? .needsFullParse
    }

    private static func slice(_ value: String, from start: Int, to end: Int? = nil) -> String {
        let utf8 = value.utf8
        let lower = utf8.index(utf8.startIndex, offsetBy: start)
        let upper = end.map { utf8.index(utf8.startIndex, offsetBy: $0) } ?? utf8.endIndex
        return String(value[lower..<upper])
    }

    public static func format(environmentID: String, threadID: String) -> String {
        if case .unscoped = scan(environmentID), case .scoped(let end, _) = scan(threadID),
           end == environmentID.utf8.count, threadID.utf8.starts(with: environmentID.utf8) {
            return threadID
        }
        let env = environmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        let raw = rawThreadID(from: threadID)
        guard !env.isEmpty else { return raw }
        return "\(env)\(separator)\(raw)"
    }

    public static func parse(_ value: String) -> Components? {
        switch scan(value) {
        case .unscoped:
            return nil
        case .scoped(let environmentEnd, let threadStart):
            return Components(
                environmentID: slice(value, from: 0, to: environmentEnd),
                threadID: slice(value, from: threadStart)
            )
        case .needsFullParse:
            return parseTrimming(value)
        }
    }

    /// The defining parse; `scan` only answers for ids where this one would trim nothing.
    static func parseTrimming(_ value: String) -> Components? {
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
        switch scan(value) {
        case .unscoped: return value
        case .scoped(_, let threadStart): return slice(value, from: threadStart)
        case .needsFullParse: break
        }
        if let parsed = parseTrimming(value) {
            return parsed.threadID
        }
        return value.trimmingCharacters(in: .whitespacesAndNewlines)
    }
}
