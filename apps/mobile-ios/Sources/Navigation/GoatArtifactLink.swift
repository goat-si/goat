import Foundation

/// A link to an artifact in a message: `goat-artifact://v1/<artifact id>[?version=<n>&host=<node id>]`, the grammar of
/// `packages/shared/src/artifactLinks.ts`. Anything else under the scheme is no link and never leaves the app.
struct GoatArtifactLink: Sendable, Equatable {
    static let scheme = "goat-artifact"

    let artifactID: String
    /// The version to show. Nil shows the latest.
    let version: Int?
    /// The mesh id of the computer that keeps it. Nil means the computer of the message.
    let host: String?

    init?(_ href: String) {
        let prefix = Self.scheme + "://v1/"
        guard href.hasPrefix(prefix) else { return nil }
        let parts = href.dropFirst(prefix.count).split(separator: "?", maxSplits: 1, omittingEmptySubsequences: false)
        let id = parts[0].utf8
        guard id.count == 36, parts[0].hasPrefix("art_"),
              id.dropFirst(4).allSatisfy({ (48...57).contains($0) || (97...102).contains($0) }) else { return nil }
        var version: Int?, host: String?
        if parts.count == 2 {
            for pair in parts[1].split(separator: "&", omittingEmptySubsequences: false) {
                let field = pair.split(separator: "=", maxSplits: 1, omittingEmptySubsequences: false)
                guard field.count == 2 else { return nil }
                let value = field[1]
                switch field[0] {
                case "version":
                    guard version == nil, (1...9).contains(value.utf8.count), value.first != "0",
                          value.utf8.allSatisfy({ (48...57).contains($0) }) else { return nil }
                    version = Int(value)
                case "host":
                    guard host == nil, (1...256).contains(value.utf8.count), let first = value.utf8.first, Self.isWord(first),
                          value.utf8.allSatisfy({ Self.isWord($0) || $0 == 45 || $0 == 46 || $0 == 95 }) else { return nil }
                    host = String(value)
                default: return nil
                }
            }
        }
        artifactID = String(parts[0])
        self.version = version
        self.host = host
    }

    private static func isWord(_ byte: UInt8) -> Bool {
        (48...57).contains(byte) || (65...90).contains(byte) || (97...122).contains(byte)
    }

    func route(machineID: String) -> GoatRoute {
        ArtifactViewerDestination.route(for: ArtifactViewerRoute(machineID: machineID, machineLabel: "", artifactID: artifactID, version: version))
    }

    // MARK: - The chip

    /// The words of a reference chip. An artifact this phone has listed shows its own title and kind, any other the link's.
    static func chipLabel(_ label: String, href: String) -> String {
        guard let link = GoatArtifactLink(href) else { return label }
        let known = KnownArtifacts.shared[link.artifactID]
        let words = label == href ? GoatL10n.sourceText("Artifact") : label
        return [known?.title ?? words, known.map { ArtifactsModel.kindLabel($0.kind) }, link.version.map { "v\($0)" }]
            .compactMap { $0 }.joined(separator: " · ")
    }

    /// The symbol of a reference chip: the artifact's kind, or a conversation for a thread.
    static func chipSymbol(href: String) -> String {
        guard let link = GoatArtifactLink(href) else { return "text.bubble" }
        return ArtifactsModel.symbol(for: KnownArtifacts.shared[link.artifactID]?.kind ?? "markdown")
    }
}

/// Titles and kinds of the artifacts this phone has listed or opened. Message text is laid out off the main actor, so this
/// has a lock. An artifact's id is random and the same everywhere, so no computer is part of the key.
final class KnownArtifacts: @unchecked Sendable {
    static let shared = KnownArtifacts()
    private static let limit = 2_000
    private let lock = NSLock()
    private var names: [String: (title: String, kind: String)] = [:]

    subscript(artifactID: String) -> (title: String, kind: String)? { lock.withLock { names[artifactID] } }

    func remember(_ records: [ArtifactRecord]) {
        lock.withLock {
            if names.count + records.count > Self.limit { names.removeAll() }
            for record in records { names[record.artifactId] = (record.title, record.kind) }
        }
    }

    func forget(_ artifactID: String) { lock.withLock { _ = names.removeValue(forKey: artifactID) } }
}
