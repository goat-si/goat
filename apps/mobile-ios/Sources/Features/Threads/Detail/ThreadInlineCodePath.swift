import Foundation

/// A file path an agent wrote as inline code, such as `Sources/App.swift:12`. A tap on it opens the file.
/// Port of `inlineCodeFilePathCandidate` (packages/goat2-client/src/shared/markdownLinks.ts).
enum ThreadInlineCodePath {
    private static let position = #":(\d+)(?::\d+|-\d+)?$"#
    private static let genericDomains: Set<String> = [
        "com", "net", "org", "io", "dev", "app", "ai", "co", "edu", "gov", "mil", "info", "biz", "xyz", "me", "tv", "gg", "chat", "cloud",
        "site", "online", "tech", "store", "link",
    ]
    private static let countryDomains: Set<String> = [
        "uk", "de", "fr", "nl", "se", "no", "fi", "dk", "pl", "ch", "at", "be", "es", "it", "pt", "eu", "us", "ca", "au", "nz", "jp", "kr",
        "cn", "br", "ru", "mx", "ie", "cz", "tr", "sg", "hk", "cc",
    ]

    /// The link a tap opens, or nil for code that names no file. The line goes behind `#L`, because `name.swift:12` reads as a URL
    /// with a scheme.
    static func href(_ code: String) -> String? {
        guard let path = candidate(code) else { return nil }
        let line = path.range(of: position, options: .regularExpression)
        let name = line.map { String(path[..<$0.lowerBound]) } ?? path
        let digits = line.map { path[$0].dropFirst().prefix { $0.isNumber } }
        guard let encoded = name.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) else { return nil }
        let href = encoded + (digits.map { "#L\($0)" } ?? "")
        guard case .file = ThreadFeedLink.classify(href) else { return nil }
        return href
    }

    static func candidate(_ code: String) -> String? {
        let trimmed = code.trimmingCharacters(in: .whitespacesAndNewlines)
        // A path with spaces reads as a command.
        guard !trimmed.isEmpty, !has(trimmed, #"[`<>\s]"#) else { return nil }
        let path = trimmed.replacingOccurrences(of: "\\", with: "/")
        let hasPosition = has(path, position)
        let bare = path.replacingOccurrences(of: position, with: "", options: .regularExpression)
        guard hasPosition || path.contains("/"), !has(bare, #"(?:^|/)(?:\.{3,}|…)(?:/|$)"#) else { return nil }
        if has(path, #"^(?:~/|\.{1,2}/|/)"#) { return path }
        // Inline code needs a file at its end. A folder stays plain code.
        guard !bare.hasSuffix("/"), let first = bare.split(separator: "/").first, !isHostName(String(first), hasPosition: hasPosition) else { return nil }
        let name = String(bare.split(separator: "/").last ?? "")
        guard !has(name, #"\d\.\d[^.]*$"#) else { return nil }
        if has(name, #"\.[A-Za-z0-9_-]+$"#) { return path }
        // `I/W217:220` is no file, and `Makefile:3` is one.
        guard hasPosition else { return nil }
        if case .file = ThreadFeedLink.classify(name) { return path }
        return bare.contains("/") ? nil : path
    }

    private static func isHostName(_ segment: String, hasPosition: Bool) -> Bool {
        guard !segment.hasPrefix(".") else { return false }
        let labels = segment.lowercased().split(separator: ".", omittingEmptySubsequences: false).map(String.init)
        if segment.lowercased() == "localhost" || has(segment, #"^\d+(?:\.\d+)+$"#) { return true }
        guard labels.count > 1, let last = labels.last else { return false }
        return genericDomains.contains(last) || (!hasPosition && countryDomains.contains(last))
    }

    private static func has(_ text: String, _ pattern: String) -> Bool { text.range(of: pattern, options: .regularExpression) != nil }
}
