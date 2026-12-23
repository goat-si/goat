import Foundation

/// Threads named in a linked prompt. Web writes them as "[Thread: title](thread:<id>)" or "(thread:<host>:<id>)"
/// (apps/web/src/lib/threadLinks.ts). The composer shows and sends "goat-thread://v1/<id>" links.
enum NewTaskThreadLinks {
    private static let link = try? NSRegularExpression(pattern: #"(?<!!)\[([^\[\]\n]{0,512})\]\(thread:([^)\s]+)\)"#)

    /// isKnown answers whether the phone knows that thread on that host. Any other link with a host stays as it is, because
    /// without its host it would name a thread of the wrong computer.
    static func mentionDraft(_ text: String, isKnown: (_ host: String, _ threadID: String) -> Bool) -> String {
        guard text.contains("](thread:"), let link else { return text }
        let source = text as NSString, code = ComposerContextSerializer.closedCodeRanges(in: text)
        var out = "", cursor = 0
        for match in link.matches(in: text, range: NSRange(location: 0, length: source.length)) {
            let end = NSMaxRange(match.range)
            guard !code.contains(where: { $0.start < end && match.range.location < $0.end }),
                  let target = target(source.substring(with: match.range(at: 2))),
                  target.host.map({ isKnown($0, target.id) }) ?? true,
                  let id = target.id.addingPercentEncoding(withAllowedCharacters: idCharacters) else { continue }
            var title = source.substring(with: match.range(at: 1)).trimmingCharacters(in: .whitespaces)
            if title.hasPrefix("Thread:") { title = title.dropFirst("Thread:".count).trimmingCharacters(in: .whitespaces) }
            out += source.substring(with: NSRange(location: cursor, length: match.range.location - cursor))
            out += "[\(title.isEmpty ? "thread" : title)](goat-thread://v1/\(id))"
            cursor = end
        }
        return out + source.substring(from: cursor)
    }

    private static let idCharacters = CharacterSet.alphanumerics.union(CharacterSet(charactersIn: "-_.~"))

    private static func target(_ rest: String) -> (host: String?, id: String)? {
        func decoded(_ part: Substring) -> String { (String(part).removingPercentEncoding ?? String(part)).trimmingCharacters(in: .whitespaces) }
        let parts = rest.split(separator: ":", maxSplits: 1, omittingEmptySubsequences: false)
        guard let id = parts.last.map(decoded), !id.isEmpty else { return nil }
        guard parts.count == 2 else { return (nil, id) }
        let host = decoded(parts[0])
        return host.isEmpty ? nil : (host == "goat2-local" ? nil : host, id)
    }
}

extension NewTaskFlowStore {
    func mentionDraft(_ prompt: String) -> String {
        NewTaskThreadLinks.mentionDraft(prompt) { host, threadID in
            let machines = (context?.environments ?? []).filter { $0.id == host || $0.label.caseInsensitiveCompare(host) == .orderedSame }
            let routing = client as? any ThreadListRoutingClient
            return ([host] + machines.map(\.id)).contains {
                routing?.groupRoute(threadID: HostScopedThreadID.format(environmentID: $0, threadID: threadID)) != nil
            }
        }
    }
}
