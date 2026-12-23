import Foundation

/// Links to threads as Web writes them: `[Thread: Title](thread:id)`, or `thread:machine:id` for one on another computer
/// (apps/web/src/composer/composerChipNodes.tsx:199).
enum GoatBotThreadLinks {
    private static let regex = try? NSRegularExpression(
        pattern: #"(?<!!)\[Thread:\s+([^\[\]\n]{1,512})\]\(thread:([^\s():]+)(?::([^\s():]+))?\)"#
    )

    /// The same links in the app's own form, outside code. `namingMachine` keeps the other computer in the address, for a
    /// link that is opened. A draft holds the thread's own ID; the computer goes along when it is sent.
    static func native(_ text: String, namingMachine: Bool) -> String {
        guard text.contains("](thread:"), let regex else { return text }
        let source = text as NSString, code = ComposerContextSerializer.closedCodeRanges(in: text)
        var result = "", cursor = 0
        for match in regex.matches(in: text, range: NSRange(location: 0, length: source.length)) {
            let start = match.range.location, end = NSMaxRange(match.range)
            if code.contains(where: { $0.start < end && start < $0.end }) { continue }
            func part(_ index: Int) -> String? {
                let range = match.range(at: index)
                guard range.location != NSNotFound else { return nil }
                let raw = source.substring(with: range)
                return raw.removingPercentEncoding ?? raw
            }
            guard let first = part(2) else { continue }
            let id = if let thread = part(3) {
                namingMachine ? HostScopedThreadID.format(environmentID: first, threadID: thread) : thread
            } else { first }
            result += source.substring(with: NSRange(location: cursor, length: start - cursor))
            result += goatBotThreadLink(id: id, title: source.substring(with: match.range(at: 1)))
            cursor = end
        }
        return result + source.substring(from: cursor)
    }

    /// Where a link without a computer opens. The bot wrote it, so its own computer comes first; a thread only one other
    /// computer has opens there.
    static func machineID(for threadID: String, botMachineID: String?, threads: [ThreadSummary]) -> String? {
        guard HostScopedThreadID.parse(threadID) == nil else { return nil }
        let owners = Set(threads.filter { HostScopedThreadID.rawThreadID(from: $0.id) == threadID }.map(\.machineID))
        if let botMachineID, owners.contains(botMachineID) || owners.count != 1 { return botMachineID }
        return owners.count == 1 ? owners.first : nil
    }
}
