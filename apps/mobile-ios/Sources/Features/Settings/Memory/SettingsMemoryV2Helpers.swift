import Foundation

public struct SettingsMemoryV2RetentionOption: Identifiable, Equatable, Sendable {
    public var id: String { value }
    public let value: String
    public let label: String
    public init(value: String, label: String) { self.value = value; self.label = label }
}

/// Pure formatting, grouping, diff, and prompt helpers ported from apps/mobile/src/features/settings/MemoryV2Screen.tsx:235-420, 635-685.
public enum SettingsMemoryV2Helpers {
    public static var retentionOptions: [SettingsMemoryV2RetentionOption] {
        [
            .init(value: "never", label: GoatL10n.sourceText("Never")),
            .init(value: "30d", label: GoatL10n.sourceText("30 days")),
            .init(value: "90d", label: GoatL10n.sourceText("90 days")),
        ]
    }

    public static let fileGroupOrder: [SettingsMemoryV2FileGroup] = [
        .core, .people, .projects, .agent, .tasks, .episodic, .external,
        .concepts, .sites, .machines, .bots, .threads, .conflicts, .companies, .other,
    ]

    public static func groupLabel(for group: SettingsMemoryV2FileGroup) -> String {
        // MemoryV2Screen.tsx:642-646
        switch group {
        case .core: return GoatL10n.sourceText("Me")
        case .people: return GoatL10n.sourceText("People & Orgs")
        case .projects: return GoatL10n.sourceText("Work & Projects")
        case .agent: return GoatL10n.sourceText("Playbooks")
        case .tasks: return GoatL10n.sourceText("Tasks")
        case .episodic: return GoatL10n.sourceText("Journal")
        case .external: return GoatL10n.sourceText("External Sources")
        case .concepts: return GoatL10n.sourceText("Concepts")
        case .sites: return GoatL10n.sourceText("Sites")
        case .machines: return GoatL10n.sourceText("Machines")
        case .bots: return GoatL10n.sourceText("Bots")
        case .threads: return GoatL10n.sourceText("Threads")
        case .conflicts: return GoatL10n.sourceText("Conflicts")
        case .companies: return GoatL10n.sourceText("Companies")
        case .other: return GoatL10n.sourceText("Other")
        }
    }

    public static func entityLabel(for kind: String) -> String {
        switch kind {
        case "person": return GoatL10n.sourceText("Person")
        case "org": return GoatL10n.sourceText("Organization")
        case "school": return GoatL10n.sourceText("School")
        case "course": return GoatL10n.sourceText("Course")
        case "service": return GoatL10n.sourceText("Service")
        case "place": return GoatL10n.sourceText("Place")
        case "other": return GoatL10n.sourceText("Other")
        default: return kind
        }
    }

    public static func sourceStateLabel(for state: String) -> String {
        switch state {
        case "ready": return GoatL10n.sourceText("Ready")
        case "indexing": return GoatL10n.sourceText("Indexing")
        case "error": return GoatL10n.sourceText("Error")
        case "missing": return GoatL10n.sourceText("Missing")
        default: return state
        }
    }

    public static func historyKindLabel(for kind: SettingsMemoryV2HistoryRunKind) -> String {
        switch kind {
        case .dreaming: return GoatL10n.sourceText("Dreaming")
        case .extraction: return GoatL10n.sourceText("Extraction")
        case .edit: return GoatL10n.sourceText("Edit")
        case .remove: return GoatL10n.sourceText("Remove")
        case .revert: return GoatL10n.sourceText("Revert")
        }
    }

    public static func retentionLabel(for value: String) -> String {
        retentionOptions.first(where: { $0.value == value })?.label ?? ""
    }

    /// MemoryV2Screen.tsx:235
    public static func containsForbiddenJargon(_ text: String) -> Bool {
        text.range(of: #"\b(?:vector|vectors|hlc|lww)\b"#, options: [.regularExpression, .caseInsensitive]) != nil
    }

    /// MemoryV2Screen.tsx:270-277
    public static func formatBytes(_ bytes: Int) -> String {
        guard bytes > 0 else { return "0 B" }
        if bytes < 1024 { return "\(bytes) B" }
        let kb = Double(bytes) / 1024.0
        if kb < 1024.0 {
            return kb >= 10.0 ? "\(Int(kb.rounded())) KB" : String(format: "%.1f KB", kb)
        }
        let mb = kb / 1024.0
        return mb >= 10.0 ? "\(Int(mb.rounded())) MB" : String(format: "%.1f MB", mb)
    }

    /// MemoryV2Screen.tsx:279-289
    public static func formatDateLabel(_ value: String?, neverLabel: String? = nil, locale: Locale = .current) -> String {
        guard let value, !value.isEmpty else { return neverLabel ?? GoatL10n.string(forKey: "settings_memory_date_never", defaultValue: "Never") }
        guard let parsed = parseISO8601Date(value) else { return value }
        let formatter = DateFormatter()
        formatter.locale = locale
        formatter.setLocalizedDateFormatFromTemplate("MMM d, j:mm")
        return formatter.string(from: parsed)
    }

    /// MemoryV2Screen.tsx:291-299
    public static func fileMatchesScope(_ file: SettingsMemoryV2FileItem, scope: SettingsMemoryV2Scope) -> Bool {
        switch scope {
        case .all:
            return true
        case .shared:
            return file.botID == nil && file.group != .bots && file.group != .threads
        case .bot(let targetBot):
            return file.botID == targetBot || file.path.hasPrefix("bots/\(targetBot)/")
        }
    }

    /// MemoryV2Screen.tsx:301-316
    public static func groupFiles(
        _ files: [SettingsMemoryV2FileItem],
        scope: SettingsMemoryV2Scope
    ) -> [SettingsMemoryV2FileSection] {
        var byGroup: [SettingsMemoryV2FileGroup: [SettingsMemoryV2FileItem]] = [:]
        for file in files where fileMatchesScope(file, scope: scope) {
            byGroup[file.group, default: []].append(file)
        }
        return fileGroupOrder.compactMap { group in
            guard let items = byGroup[group], !items.isEmpty else { return nil }
            return SettingsMemoryV2FileSection(group: group, label: groupLabel(for: group), files: items)
        }
    }

    /// MemoryV2Screen.tsx:318-335
    public static func parseAccessibleDiffLines(
        _ unifiedDiff: String,
        showMeta: Bool
    ) -> (lines: [SettingsMemoryAccessibleDiffLine], hiddenMetaCount: Int) {
        var lines: [SettingsMemoryAccessibleDiffLine] = []
        var hiddenMetaCount = 0
        for raw in unifiedDiff.split(separator: "\n", omittingEmptySubsequences: false).map(String.init) {
            if raw.isEmpty || raw.hasPrefix("---") || raw.hasPrefix("+++") || raw.hasPrefix("@@") {
                continue
            }
            if !showMeta && raw.range(of: #"^[+-]\s*updated:"#, options: [.regularExpression, .caseInsensitive]) != nil {
                hiddenMetaCount += 1
                continue
            }
            if raw.hasPrefix("+") {
                lines.append(.init(kind: .add, text: trimLeadingWhitespace(String(raw.dropFirst()))))
            } else if raw.hasPrefix("-") {
                lines.append(.init(kind: .remove, text: trimLeadingWhitespace(String(raw.dropFirst()))))
            } else {
                lines.append(.init(kind: .context, text: trimLeadingWhitespace(raw)))
            }
        }
        return (lines, hiddenMetaCount)
    }

    /// MemoryV2Screen.tsx:337-353
    public static func groupHistoryRunsByDay(
        _ runs: [SettingsMemoryV2HistoryRun],
        filter: SettingsMemoryV2HistoryFilter,
        locale: Locale = .current
    ) -> [SettingsMemoryHistoryDayGroup] {
        let filtered: [SettingsMemoryV2HistoryRun]
        if filter == .all {
            filtered = runs
        } else {
            filtered = runs.filter { $0.kind.rawValue == filter.rawValue }
        }
        var order: [String] = []
        var buckets: [String: [SettingsMemoryV2HistoryRun]] = [:]
        let formatter = DateFormatter()
        formatter.locale = locale
        formatter.setLocalizedDateFormatFromTemplate("MMM d, yyyy")
        for run in filtered {
            let label = parseISO8601Date(run.at).map { formatter.string(from: $0) } ?? run.at
            if buckets[label] == nil { order.append(label) }
            buckets[label, default: []].append(run)
        }
        return order.map { SettingsMemoryHistoryDayGroup(dayLabel: $0, runs: buckets[$0] ?? []) }
    }

    /// MemoryV2Screen.tsx:355-365, 660-673
    public static func formatSemanticStateLabel(_ semantic: SettingsMemoryV2Semantic) -> String {
        switch semantic.state {
        case .disabled: return GoatL10n.sourceText("Disabled (keyword search active)")
        case .notDownloaded: return GoatL10n.sourceText("Not downloaded (keyword fallback)")
        case .downloading:
            if let pct = semantic.downloadPercent {
                let display = pct.rounded() == pct ? "\(Int(saturating: pct))" : String(format: "%.1f", pct)
                return GoatL10n.sourceText("Downloading \("\(display)%")")
            }
            return GoatL10n.sourceText("Downloading model...")
        case .readyWarm: return GoatL10n.sourceText("Ready (Warm, \(formatBytes(semantic.ramBytes)))")
        case .readyUnloaded: return GoatL10n.sourceText("Ready (Idle, loads on demand)")
        case .fallbackFtsOnly: return GoatL10n.sourceText("Keyword fallback active")
        case .error:
            if let error = semantic.error, !error.isEmpty { return GoatL10n.sourceText("Error: \(error)") }
            return GoatL10n.sourceText("Download error")
        }
    }

    /// MemoryV2Screen.tsx:405-418
    public static func resolveEffectivePromptSlots(
        _ snapshot: SettingsMemoryV2Snapshot,
        scope: SettingsMemoryV2Scope
    ) -> [SettingsMemoryV2PromptSlot] {
        guard case .bot(let botID) = scope,
              let bot = snapshot.bots.first(where: { $0.botID == botID }) else {
            return snapshot.effectivePromptSlots
        }
        return snapshot.effectivePromptSlots.map { slot in
            if slot.path == "USER.md" || slot.path == "MEMORY.md" {
                return bot.excludeSharedMemory
                    ? SettingsMemoryV2PromptSlot(
                        slot: slot.slot, path: slot.path, charsUsed: slot.charsUsed,
                        charsBudget: slot.charsBudget, truncatedChars: slot.truncatedChars,
                        included: false, reason: GoatL10n.sourceText("Shared account memory excluded for this bot.")
                    )
                    : slot
            }
            if slot.path?.hasPrefix("bots/") == true {
                return SettingsMemoryV2PromptSlot(
                    slot: slot.slot, path: "bots/\(bot.botID)/MEMORY.md", charsUsed: bot.botMemoryCharsUsed,
                    charsBudget: bot.botMemoryCharsBudget, truncatedChars: slot.truncatedChars,
                    included: true, reason: nil
                )
            }
            return slot
        }
    }

    /// MemoryV2Screen.tsx:674-684
    public static func promptReasonLabel(_ reason: String) -> String {
        switch reason {
        case "missing": return GoatL10n.sourceText("Not loaded")
        case "empty": return GoatL10n.sourceText("Empty")
        case "unverified": return GoatL10n.sourceText("Not verified")
        case "read_error": return GoatL10n.sourceText("Could not read this file")
        case "excluded_shared_memory": return GoatL10n.sourceText("Shared account memory is excluded for this bot.")
        case "Shared account memory excluded for this bot.": return GoatL10n.sourceText("Shared account memory excluded for this bot.")
        case "Loaded only on bot threads for the active bot.": return GoatL10n.sourceText("Loaded only on bot threads for the active bot.")
        case "Filing guide only; never injected on normal turns.": return GoatL10n.sourceText("Filing guide only; never injected on normal turns.")
        default: return reason
        }
    }

    /// MemoryV2Screen.tsx:460-462
    public static func compactNotice(freedBytes: Int) -> String {
        freedBytes > 0
            ? GoatL10n.sourceText("Compacted memory, freed \(formatBytes(freedBytes))")
            : GoatL10n.sourceText("Compacted memory, already compact")
    }

    public static func fileDisplayName(for path: String) -> String {
        path.split(separator: "/").last.map(String.init) ?? path
    }

    private static func trimLeadingWhitespace(_ value: String) -> String {
        var result = value
        while result.first?.isWhitespace == true { result.removeFirst() }
        return result
    }

    private static func parseISO8601Date(_ value: String) -> Date? {
        let fractional = ISO8601DateFormatter()
        fractional.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        if let date = fractional.date(from: value) { return date }
        let plain = ISO8601DateFormatter()
        plain.formatOptions = [.withInternetDateTime]
        return plain.date(from: value)
    }
}
