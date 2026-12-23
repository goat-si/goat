import Foundation

#if !canImport(GoatClientCore)
/// `mentioned_thread` and `is_place_in_app` of `crates/goat2-client-markdown/src/links.rs`, for builds without the Rust core.
enum MarkdownAppLinkFallback {
    private static let places: Set<String> = [
        "approvals", "artifact", "artifacts", "bot", "bots", "decisions", "handoff", "handoffs", "inbox", "library", "media", "new",
        "notes", "pr", "projects", "prs", "pull-requests", "settings", "thread", "threads",
    ]
    private static let blockedSettings = [["account", "delete"], ["auth"], ["environment-new"], ["waitlist"]]

    /// Nil when `href` is a file position (`thread:42`).
    static func target(scheme: String, rest: String, href: String) -> RustRichMarkdownLinkTargetDTO? {
        if rest.range(of: #"^\d{1,9}(?::\d{1,9}|-\d{1,9})?$"#, options: .regularExpression) != nil { return nil }
        guard scheme == "thread" else { return isPlaceInApp(rest) ? .context(href: href) : .blocked(isDangerous: false) }
        return mentionedThread(rest).map { .thread(threadID: $0) } ?? .blocked(isDangerous: false)
    }

    private static func mentionedThread(_ rest: String) -> String? {
        let parts = rest.split(separator: ":", maxSplits: 1, omittingEmptySubsequences: false).map(String.init)
        func isID(_ part: String) -> Bool {
            !part.contains(where: { "?#:".contains($0) }) && isLinkSegment(part) && !decoded(decoded(part)).contains("/")
        }
        guard let id = parts.last, parts.allSatisfy(isID) else { return nil }
        return parts.count == 2 ? "goat2-remote:\(parts[0]):\(decoded(id))" : decoded(id)
    }

    private static func isPlaceInApp(_ rest: String) -> Bool {
        guard rest.hasPrefix("//") else { return false }
        let path = rest.dropFirst(2).prefix { $0 != "?" && $0 != "#" }
        let segments = path.split(separator: "/").map(String.init)
        guard !path.hasPrefix("/"), let head = segments.first?.lowercased(), places.contains(head),
              segments.dropFirst().allSatisfy(isLinkSegment) else { return false }
        // The app decodes a path before or after it splits it, so an encoded slash counts as one here.
        let steps = segments.dropFirst().flatMap { decoded(decoded($0)).lowercased().split(separator: "/") }
            .map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        if head == "settings", blockedSettings.contains(where: { steps.starts(with: $0) }) { return false }
        return !steps.contains("git-confirm")
    }

    private static func isLinkSegment(_ part: String) -> Bool {
        let once = decoded(part), twice = decoded(once)
        guard !part.isEmpty, !(part.contains("%") && once == part), !part.contains(where: \.isWhitespace) else { return false }
        return [part, once, twice].allSatisfy { text in
            !text.contains("\\") && !text.unicodeScalars.contains { CharacterSet.controlCharacters.contains($0) }
                && !text.split(separator: "/", omittingEmptySubsequences: false).contains { $0 == "." || $0 == ".." }
        }
    }

    private static func decoded(_ text: String) -> String { text.removingPercentEncoding ?? text }
}
#endif
