import SwiftUI

// MARK: - PR Watch Parser & Compact Row (RN `prWatchWake.ts` + `prWatchLabels.ts` + `PrWatchEventRow.tsx`)

public enum ThreadPrWatchStatus: String, Sendable, Equatable {
    case merged, closed, stopped
    case checksFailed = "checks_failed"
    case conflict
    case queueRemoved = "queue_removed"
    case rebase, approval, comment
    case checksPassed = "checks_passed"
    case noChecks = "no_checks"
    case other

    static let eventPriority: [ThreadPrWatchStatus] = [
        .checksFailed, .conflict, .queueRemoved, .rebase, .approval, .comment, .checksPassed, .noChecks, .other,
    ]
}

public struct ThreadPrWatchDetail: Sendable, Equatable {
    public let text: String
    public let url: String?
    public init(text: String, url: String? = nil) { self.text = text; self.url = url }
}

public struct ThreadPrWatchEvent: Sendable, Equatable {
    public let kind: ThreadPrWatchStatus
    public let count: Int?
    public let required: Bool
    public let commit: String?
    public let base: String?
    public let text: String?
    public let details: [ThreadPrWatchDetail]
    public let earlier: Bool

    public init(
        kind: ThreadPrWatchStatus, count: Int? = nil, required: Bool = false, commit: String? = nil,
        base: String? = nil, text: String? = nil, details: [ThreadPrWatchDetail] = [], earlier: Bool = false
    ) {
        self.kind = kind; self.count = count; self.required = required; self.commit = commit
        self.base = base; self.text = text; self.details = details; self.earlier = earlier
    }
}

public struct ThreadPrWatchItem: Sendable, Equatable {
    public let number: Int
    public let url: String
    public let status: ThreadPrWatchStatus
    public let events: [ThreadPrWatchEvent]
    public let stoppedWatching: Bool

    public init(number: Int, url: String, status: ThreadPrWatchStatus, events: [ThreadPrWatchEvent], stoppedWatching: Bool) {
        self.number = number; self.url = url; self.status = status; self.events = events; self.stoppedWatching = stoppedWatching
    }
}

public struct ThreadPrWatchWake: Sendable, Equatable {
    public let items: [ThreadPrWatchItem]
    public init(items: [ThreadPrWatchItem]) { self.items = items }
}

public enum ThreadPrWatchParser {
    private static let batchHeaderRegex = try? NSRegularExpression(pattern: #"^Updates on (\d+) pull requests GOAT is watching for you, oldest first:$"#)
    private static let updateHeaderRegex = try? NSRegularExpression(pattern: #"^Update on pull request #(\d+) \((\S+)\), which GOAT is watching for you:$"#)
    private static let terminalHeaderRegex = try? NSRegularExpression(pattern: #"^Pull request #(\d+) \((\S+)\) was (merged|closed), so GOAT stopped watching it\.$"#)
    private static let readFailedRegex = try? NSRegularExpression(pattern: #"^GOAT stopped watching pull request #(\d+) \((\S+)\) because it failed to read it from the host \d+ times in a row\. Check it yourself, and call goat_pull_request_watch only if it is still open\.$"#)
    private static let checksFailedRegex = try? NSRegularExpression(pattern: #"^Checks failed(?: on ([0-9A-Za-z]+))?:$"#)
    private static let checksPassedRegex = try? NSRegularExpression(pattern: #"^All (\d+) (required )?checks? passed(?: on ([0-9A-Za-z]+))?\.$"#)
    private static let commentsRegex = try? NSRegularExpression(pattern: #"^(\d+) new comments?:$"#)
    private static let conflictRegex = try? NSRegularExpression(pattern: #"^The branch now conflicts with (.+)\.$"#)
    private static let rebaseRegex = try? NSRegularExpression(pattern: #"^The branch requires a rebase onto (.+)\.$"#)
    private static let approvalRegex = try? NSRegularExpression(pattern: #"^(\d+) workflow runs? (?:is|are) awaiting approval\.$"#)
    private static let noChecksRegex = try? NSRegularExpression(pattern: #"^No checks have reported(?: on ([0-9A-Za-z]+))? after (\d+) minutes?\."#)
    private static let queueRemovedRegex = try? NSRegularExpression(pattern: #"^It was removed from the merge queue without merging(?:: ([\s\S]*))?\.$"#)
    private static let trailingURLRegex = try? NSRegularExpression(pattern: #"^([\s\S]*?)\s+(https?://\S+)$"#)
    private static let commentStartRegex = try? NSRegularExpression(pattern: #"^ {2}- [^\s:]+: "#)
    private static let leadingRuntimeNoteRegex = try? NSRegularExpression(pattern: #"^\[GOAT runtime note:\s*([\s\S]*?)\](?:\s|$)"#)

    private static let progressNote = "Look into each item and act on it as your task requires. This PR stays linked and watched, so do not link, watch, or list it again. End your turn when you are done, and GOAT wakes you on the next change. When you hand the work back to the user, call goat_pull_request_unwatch first so the thread returns to their inbox."
    private static let batchNote = "Look into each item and act on it as your task requires. These PRs stay linked and watched, so do not link, watch, or list them again. End your turn when you are done, and GOAT wakes you on the next change. When you hand the work back to the user, call goat_pull_request_unwatch for each watched PR first so the thread returns to their inbox."
    private static let exhaustedNote = "GOAT stopped watching after 10 comment-only updates in a row. Call goat_pull_request_watch to watch it again."
    private static let earlierHeader = "Earlier watch events retained as context:"
    private static let omittedHeader = "Earlier retained watch events were omitted after reaching the limit."

    private struct EventDraft {
        var kind: ThreadPrWatchStatus
        var count: Int?; var required = false; var commit: String?; var base: String?
        var textParts: [String]?; var details: [[String]] = []; var earlier: Bool
    }
    private struct ItemDraft {
        var number: Int; var url: String; var terminal: ThreadPrWatchStatus?
        var events: [EventDraft] = []; var stopped: Bool; var earlier = false
    }

    public static func parse(_ rawText: String) -> ThreadPrWatchWake? {
        var trimmed = rawText.replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "\r", with: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
        for _ in 0..<6 {
            guard let regex = leadingRuntimeNoteRegex, let m = firstMatch(regex, in: trimmed),
                  let range = Range(m.range, in: trimmed) else { break }
            trimmed = String(trimmed[range.upperBound...]).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        var body = stripSuffix(stripSuffix(trimmed, batchNote), progressNote)
        while let last = body.last, last.isWhitespace || last.isNewline { body.removeLast() }
        let lines = body.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        guard let first = lines.first else { return nil }

        let start: Int
        if match(batchHeaderRegex, in: first) != nil { start = 1 }
        else if match(updateHeaderRegex, in: first) != nil || match(terminalHeaderRegex, in: first) != nil
            || match(readFailedRegex, in: first) != nil { start = 0 }
        else { return nil }

        var items: [ItemDraft] = []
        for line in lines[start...] {
            if let m = match(updateHeaderRegex, in: line),
               let number = capture(m, 1, in: line).flatMap(Int.init), let url = capture(m, 2, in: line) {
                items.append(ItemDraft(number: number, url: url, terminal: nil, stopped: false)); continue
            }
            if let m = match(terminalHeaderRegex, in: line),
               let number = capture(m, 1, in: line).flatMap(Int.init),
               let url = capture(m, 2, in: line), let termRaw = capture(m, 3, in: line) {
                items.append(ItemDraft(number: number, url: url, terminal: termRaw == "merged" ? .merged : .closed, stopped: true)); continue
            }
            if let m = match(readFailedRegex, in: line),
               let number = capture(m, 1, in: line).flatMap(Int.init), let url = capture(m, 2, in: line) {
                if let lastIdx = items.indices.last, items[lastIdx].number == number { items[lastIdx].stopped = true }
                else { items.append(ItemDraft(number: number, url: url, terminal: nil, stopped: true)) }
                continue
            }
            guard let itemIdx = items.indices.last else {
                if line.trimmingCharacters(in: .whitespaces).isEmpty { continue }
                return nil
            }
            let lastEventIdx = items[itemIdx].events.indices.last
            let lastDetailIdx = lastEventIdx.flatMap { items[itemIdx].events[$0].details.indices.last }
            let inComment = lastEventIdx.map { items[itemIdx].events[$0].kind == .comment } == true && lastDetailIdx != nil

            if line == exhaustedNote {
                items[itemIdx].stopped = true
            } else if inComment, line.hasPrefix("  - "), let eIdx = lastEventIdx, let dIdx = lastDetailIdx {
                let announced = items[itemIdx].events[eIdx].count ?? Int.max
                if match(commentStartRegex, in: line) != nil && items[itemIdx].events[eIdx].details.count < announced {
                    items[itemIdx].events[eIdx].details.append([String(line.dropFirst(4))])
                } else {
                    items[itemIdx].events[eIdx].details[dIdx].append("\n\(line)")
                }
            } else if inComment, line.hasPrefix("- "), let eIdx = lastEventIdx, let dIdx = lastDetailIdx,
                      !isHostEvent(String(line.dropFirst(2)).trimmingCharacters(in: .whitespaces)) {
                items[itemIdx].events[eIdx].details[dIdx].append("\n\(line)")
            } else if line.hasPrefix("  - ") {
                guard let eIdx = lastEventIdx else { return nil }
                items[itemIdx].events[eIdx].details.append([String(line.dropFirst(4))])
            } else if line.hasPrefix("- ") {
                let eventLine = String(line.dropFirst(2)).trimmingCharacters(in: .whitespaces)
                if eventLine == earlierHeader { items[itemIdx].earlier = true }
                else { items[itemIdx].events.append(classifyEvent(eventLine, earlier: items[itemIdx].earlier)) }
            } else if let eIdx = lastEventIdx, let dIdx = lastDetailIdx {
                items[itemIdx].events[eIdx].details[dIdx].append("\n\(line)")
            } else if let eIdx = lastEventIdx, items[itemIdx].events[eIdx].textParts != nil {
                items[itemIdx].events[eIdx].textParts?.append("\n\(line)")
            } else if !line.trimmingCharacters(in: .whitespaces).isEmpty {
                return nil
            }
        }

        guard !items.isEmpty, !items.contains(where: { $0.terminal == nil && $0.events.isEmpty && !$0.stopped }) else { return nil }
        return ThreadPrWatchWake(items: items.map { draft in
            let finished = draft.events.map(finishEvent)
            let status: ThreadPrWatchStatus
            if let terminal = draft.terminal { status = terminal }
            else if let urgent = ThreadPrWatchStatus.eventPriority.first(where: { kind in
                finished.contains { !$0.earlier && $0.kind == kind }
            }) { status = urgent }
            else { status = draft.stopped ? .stopped : (finished.first?.kind ?? .other) }
            return ThreadPrWatchItem(number: draft.number, url: draft.url, status: status, events: finished, stoppedWatching: draft.stopped)
        })
    }

    public static func freshEvents(for item: ThreadPrWatchItem) -> [ThreadPrWatchEvent] {
        item.events.filter { !$0.earlier }.sorted { lhs, rhs in
            (ThreadPrWatchStatus.eventPriority.firstIndex(of: lhs.kind) ?? 99) < (ThreadPrWatchStatus.eventPriority.firstIndex(of: rhs.kind) ?? 99)
        }
    }

    public static func statusLabel(_ status: ThreadPrWatchStatus, locale: Locale) -> String {
        switch status {
        case .merged: return GoatL10n.sourceText("Merged", locale: locale)
        case .closed: return GoatL10n.sourceText("Closed", locale: locale)
        case .stopped: return GoatL10n.sourceText("GOAT stopped watching", locale: locale)
        case .checksFailed: return GoatL10n.sourceText("Checks failed", locale: locale)
        case .conflict: return GoatL10n.sourceText("Conflict", locale: locale)
        case .queueRemoved: return GoatL10n.sourceText("Left merge queue", locale: locale)
        case .rebase: return GoatL10n.sourceText("Needs rebase", locale: locale)
        case .approval: return GoatL10n.sourceText("Awaiting approval", locale: locale)
        case .comment: return GoatL10n.sourceText("New comments", locale: locale)
        case .checksPassed: return GoatL10n.sourceText("Checks passed", locale: locale)
        case .noChecks: return GoatL10n.sourceText("No checks", locale: locale)
        case .other: return GoatL10n.sourceText("Update", locale: locale)
        }
    }

    public static func eventLabel(_ event: ThreadPrWatchEvent, locale: Locale) -> String {
        let count = event.count ?? 0
        switch event.kind {
        case .checksPassed:
            guard let c = event.count else { return statusLabel(.checksPassed, locale: locale) }
            if event.required {
                return c == 1 ? GoatL10n.sourceText("1 required check passed", locale: locale)
                    : GoatL10n.sourceText("All \(c) required checks passed", locale: locale)
            }
            return c == 1 ? GoatL10n.sourceText("1 check passed", locale: locale)
                : GoatL10n.sourceText("All \(c) checks passed", locale: locale)
        case .checksFailed:
            guard count > 0 else { return statusLabel(.checksFailed, locale: locale) }
            return count == 1 ? GoatL10n.sourceText("1 check failed", locale: locale)
                : GoatL10n.sourceText("\(count) checks failed", locale: locale)
        case .comment:
            return count == 1 ? GoatL10n.sourceText("1 new comment", locale: locale)
                : GoatL10n.sourceText("\(count) new comments", locale: locale)
        case .approval:
            return count == 1 ? GoatL10n.sourceText("1 workflow run awaiting approval", locale: locale)
                : GoatL10n.sourceText("\(count) workflow runs awaiting approval", locale: locale)
        case .conflict:
            return GoatL10n.sourceText("Conflicts with \(event.base ?? "")", locale: locale)
        case .rebase:
            return GoatL10n.sourceText("Needs a rebase onto \(event.base ?? "")", locale: locale)
        case .queueRemoved:
            return GoatL10n.sourceText("Removed from the merge queue", locale: locale)
        case .noChecks:
            guard let mins = event.count else { return GoatL10n.sourceText("No checks have reported", locale: locale) }
            return mins == 1 ? GoatL10n.sourceText("No checks have reported after 1 minute", locale: locale)
                : GoatL10n.sourceText("No checks have reported after \(mins) minutes", locale: locale)
        default:
            return event.text ?? statusLabel(.other, locale: locale)
        }
    }

    public static func summaryLabel(for wake: ThreadPrWatchWake, locale: Locale) -> String {
        if wake.items.count == 1, let item = wake.items.first {
            let fresh = freshEvents(for: item)
            let status = (item.status == .merged || item.status == .closed || fresh.isEmpty)
                ? statusLabel(item.status, locale: locale)
                : fresh.map { eventLabel($0, locale: locale) }.joined(separator: ", ")
            return "PR #\(item.number) · \(status)"
        }
        var groups: [(status: ThreadPrWatchStatus, numbers: [Int])] = []
        for item in wake.items {
            if let idx = groups.firstIndex(where: { $0.status == item.status }) { groups[idx].numbers.append(item.number) }
            else { groups.append((item.status, [item.number])) }
        }
        let groupText = groups.map { group in
            let label = statusLabel(group.status, locale: locale)
            return group.numbers.count > 4 ? "\(label) (\(group.numbers.count))" : "\(label) " + group.numbers.map { "#\($0)" }.joined(separator: ", ")
        }.joined(separator: ", ")
        let prefix = wake.items.count == 1 ? GoatL10n.sourceText("1 PR update", locale: locale)
            : GoatL10n.sourceText("\(wake.items.count) PR updates", locale: locale)
        return "\(prefix) · \(groupText)"
    }

    public static func cleanDetailBody(for wake: ThreadPrWatchWake, locale: Locale) -> String {
        wake.items.map { item in
            var lines = ["#\(item.number) · \(statusLabel(item.status, locale: locale))"]
            for event in item.events {
                lines.append("• \(eventLabel(event, locale: locale))\(event.commit.map { " (\($0))" } ?? "")")
                for detail in event.details { lines.append("  - \(detail.text)") }
            }
            return lines.joined(separator: "\n")
        }.joined(separator: "\n\n")
    }

    private static func classifyEvent(_ line: String, earlier: Bool) -> EventDraft {
        if let m = match(checksFailedRegex, in: line) { return EventDraft(kind: .checksFailed, commit: capture(m, 1, in: line), earlier: earlier) }
        if let m = match(checksPassedRegex, in: line) {
            return EventDraft(kind: .checksPassed, count: capture(m, 1, in: line).flatMap(Int.init), required: capture(m, 2, in: line) != nil, commit: capture(m, 3, in: line), earlier: earlier)
        }
        if let m = match(commentsRegex, in: line) { return EventDraft(kind: .comment, count: capture(m, 1, in: line).flatMap(Int.init), earlier: earlier) }
        if let m = match(conflictRegex, in: line) { return EventDraft(kind: .conflict, base: capture(m, 1, in: line) ?? "", earlier: earlier) }
        if let m = match(rebaseRegex, in: line) { return EventDraft(kind: .rebase, base: capture(m, 1, in: line) ?? "", earlier: earlier) }
        if line.hasPrefix("It was removed from the merge queue without merging") { return EventDraft(kind: .queueRemoved, textParts: [line], earlier: earlier) }
        if let m = match(approvalRegex, in: line) { return EventDraft(kind: .approval, count: capture(m, 1, in: line).flatMap(Int.init), earlier: earlier) }
        if let m = match(noChecksRegex, in: line) { return EventDraft(kind: .noChecks, count: capture(m, 2, in: line).flatMap(Int.init), commit: capture(m, 1, in: line), earlier: earlier) }
        return EventDraft(kind: .other, textParts: [line], earlier: earlier)
    }

    private static func isHostEvent(_ line: String) -> Bool {
        line == earlierHeader || line == omittedHeader || classifyEvent(line, earlier: false).kind != .other
    }

    private static func finishEvent(_ draft: EventDraft) -> ThreadPrWatchEvent {
        var details = draft.details.map { parseDetail($0.joined()) }
        var text = draft.textParts?.joined()
        if draft.kind == .queueRemoved, let raw = text?.trimmingCharacters(in: .whitespacesAndNewlines) {
            if let m = match(queueRemovedRegex, in: raw),
               let reason = capture(m, 1, in: raw)?.trimmingCharacters(in: .whitespacesAndNewlines), !reason.isEmpty {
                details = [ThreadPrWatchDetail(text: reason)]
            } else { details = [] }
            text = nil
        }
        return ThreadPrWatchEvent(
            kind: draft.kind, count: draft.kind == .checksFailed ? details.count : draft.count,
            required: draft.required, commit: draft.commit, base: draft.base, text: text, details: details, earlier: draft.earlier
        )
    }

    private static func parseDetail(_ raw: String) -> ThreadPrWatchDetail {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if let m = match(trailingURLRegex, in: trimmed),
           let body = capture(m, 1, in: trimmed)?.trimmingCharacters(in: .whitespacesAndNewlines),
           let url = capture(m, 2, in: trimmed) {
            return ThreadPrWatchDetail(text: body, url: url)
        }
        return ThreadPrWatchDetail(text: trimmed)
    }

    private static func stripSuffix(_ text: String, _ suffix: String) -> String {
        text.hasSuffix(suffix) ? String(text.dropLast(suffix.count)) : text
    }
    private static func firstMatch(_ regex: NSRegularExpression, in text: String) -> NSTextCheckingResult? {
        regex.firstMatch(in: text, range: NSRange(text.startIndex..., in: text))
    }
    private static func match(_ regex: NSRegularExpression?, in text: String) -> NSTextCheckingResult? {
        regex.flatMap { firstMatch($0, in: text) }
    }
    private static func capture(_ match: NSTextCheckingResult, _ idx: Int, in text: String) -> String? {
        guard idx < match.numberOfRanges else { return nil }
        let r = match.range(at: idx)
        guard r.location != NSNotFound, let range = Range(r, in: text) else { return nil }
        return String(text[range])
    }
}

struct ThreadPrWatchEventRowView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.openURL) private var openURL
    let wake: ThreadPrWatchWake
    let timestampLabel: String
    @State private var isExpanded = false

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 16, style: .continuous)
        let singleURL = wake.items.count == 1 ? wake.items.first?.url : nil
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 4) {
                Button { withAnimation(.snappy(duration: 0.18)) { isExpanded.toggle() } } label: {
                    HStack(spacing: 8) {
                        Image(systemName: "arrow.triangle.pull").font(.system(size: 13, weight: .medium)).foregroundStyle(palette.iconMuted.color).accessibilityHidden(true)
                        Text(ThreadPrWatchParser.summaryLabel(for: wake, locale: effectiveLocale))
                            .font(.footnote.weight(.medium)).foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(2).multilineTextAlignment(.leading)
                        Spacer(minLength: 4)
                        if !timestampLabel.isEmpty {
                            Text(timestampLabel).font(ThreadRNFeedStyle.footerTimestampFont).monospacedDigit().foregroundStyle(palette.foregroundMuted.color)
                        }
                        Image(systemName: isExpanded ? "chevron.down" : "chevron.right").font(.system(size: 11, weight: .semibold)).foregroundStyle(palette.iconMuted.color).accessibilityHidden(true)
                    }
                    .padding(.leading, 12)
                    .padding(.trailing, singleURL == nil ? 12 : 4)
                    .padding(.vertical, 8)
                    .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)

                if let singleURL {
                    Button { openSafeURL(singleURL) } label: {
                        Image(systemName: "arrow.up.right")
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(palette.iconMuted.color)
                            .frame(width: 34, height: GoatTokens.Layout.minTouchTarget)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .padding(.trailing, 4)
                    .accessibilityLabel(GoatL10n.sourceText("Open pull request", locale: effectiveLocale))
                }
            }

            if isExpanded {
                VStack(alignment: .leading, spacing: 10) {
                    ForEach(Array(wake.items.enumerated()), id: \.offset) { _, item in prItemDetail(item) }
                }
                .padding(.leading, 32).padding(.trailing, 12).padding(.bottom, 10)
            }
        }
        .background(palette.card.color, in: shape)
        .overlay(shape.strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth))
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func prItemDetail(_ item: ThreadPrWatchItem) -> some View {
        let fresh = item.events.filter { !$0.earlier }
        let earlier = item.events.filter(\.earlier)
        let terminal = item.status == .merged || item.status == .closed
        return VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Button { openSafeURL(item.url) } label: {
                    HStack(spacing: 3) {
                        Text(verbatim: "#\(item.number)").font(.subheadline.weight(.semibold)).monospacedDigit().foregroundStyle(palette.foreground.color)
                        Image(systemName: "arrow.up.right").font(.system(size: 10, weight: .medium)).foregroundStyle(palette.iconMuted.color)
                    }
                }.buttonStyle(.plain)
                Text(ThreadPrWatchParser.statusLabel(item.status, locale: effectiveLocale))
                    .font(.caption2.weight(.medium)).foregroundStyle(statusColor(item.status))
                    .padding(.horizontal, 6).padding(.vertical, 2).background(palette.recessedTray.color, in: Capsule())
                if item.stoppedWatching && !terminal {
                    Text(GoatL10n.sourceText("GOAT stopped watching", locale: effectiveLocale)).font(.caption).foregroundStyle(palette.foregroundMuted.color)
                }
            }
            if !fresh.isEmpty { eventList(fresh) }
            if !earlier.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    Text(GoatL10n.sourceText("Earlier", locale: effectiveLocale)).font(.caption).foregroundStyle(palette.foregroundMuted.color)
                    eventList(earlier)
                }.opacity(0.8)
            }
        }
    }

    private func eventList(_ events: [ThreadPrWatchEvent]) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            ForEach(Array(events.enumerated()), id: \.offset) { _, event in
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 6) {
                        Text(ThreadPrWatchParser.eventLabel(event, locale: effectiveLocale)).font(.footnote).foregroundStyle(palette.foregroundMuted.color)
                        if let commit = event.commit, !commit.isEmpty {
                            Text(commit).font(.caption2).monospaced().foregroundStyle(palette.foregroundMuted.color)
                        }
                    }
                    ForEach(Array(event.details.enumerated()), id: \.offset) { _, detail in
                        HStack(alignment: .top, spacing: 6) {
                            Text(detail.text).font(.caption).foregroundStyle(palette.foregroundMuted.color).frame(maxWidth: .infinity, alignment: .leading)
                            if let urlString = detail.url {
                                Button { openSafeURL(urlString) } label: {
                                    Image(systemName: "arrow.up.right").font(.system(size: 11, weight: .medium)).foregroundStyle(palette.iconMuted.color)
                                }.buttonStyle(.plain).accessibilityLabel(GoatL10n.sourceText("Open link", locale: effectiveLocale))
                            }
                        }.padding(.leading, 10)
                    }
                }
            }
        }
    }

    private func statusColor(_ status: ThreadPrWatchStatus) -> Color {
        switch status {
        case .checksFailed, .conflict, .queueRemoved: return palette.danger.color
        case .rebase, .approval: return palette.warning.color
        case .merged, .checksPassed: return palette.statusOnline.color
        default: return palette.foregroundMuted.color
        }
    }

    private func openSafeURL(_ raw: String) {
        guard let url = URL(string: raw), let scheme = url.scheme?.lowercased(), scheme == "https" || scheme == "http" else { return }
        openURL(url)
    }
}

struct ThreadBoardWakeEventRowView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.threadDeliveryContext) private var deliveryContext
    let wake: ThreadBoardWakePresentation
    let timestampLabel: String
    @State private var isExpanded = false

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    /// RN `BoardWakeEventRow.tsx:22`: opens the thread's Board sheet when this wake names the thread's own board.
    private var matchingBoardOpener: (() -> Void)? {
        guard let openBoard = deliveryContext?.openBoard else { return nil }
        if let activeBoardID = deliveryContext?.boardID, let wakeBoardID = wake.boardID, activeBoardID != wakeBoardID {
            return nil
        }
        return openBoard
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 16, style: .continuous)
        let title = GoatL10n.sourceText("Board update", locale: effectiveLocale)
        let openBoard = matchingBoardOpener

        VStack(alignment: .leading, spacing: 0) {
            Button {
                if let openBoard {
                    openBoard()
                } else {
                    withAnimation(.snappy(duration: 0.18)) { isExpanded.toggle() }
                }
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: "square.grid.2x2").font(.system(size: 13, weight: .medium)).foregroundStyle(palette.iconMuted.color).accessibilityHidden(true)
                    Text(title).font(.footnote.weight(.medium)).foregroundStyle(palette.foregroundMuted.color).lineLimit(1)
                    Spacer(minLength: 4)
                    if !timestampLabel.isEmpty {
                        Text(timestampLabel).font(ThreadRNFeedStyle.footerTimestampFont).monospacedDigit().foregroundStyle(palette.foregroundMuted.color)
                    }
                    Image(systemName: openBoard != nil ? "chevron.right" : (isExpanded ? "chevron.down" : "chevron.right"))
                        .font(.system(size: 11, weight: .semibold)).foregroundStyle(palette.iconMuted.color).accessibilityHidden(true)
                }
                .padding(.horizontal, 12).padding(.vertical, 8)
                .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(openBoard != nil ? GoatL10n.sourceText("Open board", locale: effectiveLocale) : title)

            if openBoard == nil, isExpanded {
                VStack(alignment: .leading, spacing: 4) {
                    if let boardID = wake.boardID, !boardID.isEmpty {
                        Text(ThreadRemoteReportsParser.shortThreadIDLabel(boardID))
                            .font(.caption2.weight(.medium)).monospaced().foregroundStyle(palette.foregroundMuted.color)
                            .padding(.horizontal, 6).padding(.vertical, 2).background(palette.recessedTray.color, in: Capsule())
                    }
                    Text(wake.detailBody).font(.caption).foregroundStyle(palette.foregroundMuted.color).fixedSize(horizontal: false, vertical: true)
                }
                .padding(.leading, 32).padding(.trailing, 12).padding(.bottom, 10)
            }
        }
        .background(palette.card.color, in: shape)
        .overlay(shape.strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth))
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
