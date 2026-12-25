import SwiftUI

/// One row of the composer `/` menu.
public struct ComposerSlashCommand: Identifiable, Sendable, Equatable {
    public enum Action: Sendable, Equatable {
        case openModelPicker
        case openStatus
        case openBoard
        case setInteractionMode(ComposerInteractionMode)
        /// Replaces the `/` token with this text (`/side `, `/btw `, `/name `).
        case insert(String)
        case fork
        case clear
        case addSecret
    }

    public var id: String { name }
    public let name: String
    public let description: String
    public let action: Action

    public var label: String { "/\(name)" }
}

/// What gates each built-in command. RN `use-composer-command-menu.ts:155-313` and `ThreadComposer.tsx:303-351`.
public struct ComposerSlashContext: Sendable, Equatable {
    public var hasThread: Bool = true
    public var canOpenStatus: Bool = false
    public var canOpenBoard: Bool = false
    public var providerOffersPlan: Bool = false
    /// The `/` token starts at offset 0 of the draft (`trigger.rangeStart === 0`).
    public var atMessageStart: Bool = true
    public var sideChatAllowed: Bool = false
    public var offersFork: Bool = false
    public var reservesFork: Bool = false
    public var canClear: Bool = false
    public var offersSecret: Bool = false
    public var hasCompactableConversation: Bool = true
    public var providerCommands: [ComposerProviderSlashCommand] = []
    /// User-invocable skills appended to the `/` menu as `/skill:<name>` (inserting `$<name> `).
    public var skills: [ComposerSkillEntry] = []

    public init() {}
}

/// Ordered `/` catalog. Built-ins first in RN order, then provider commands in host order,
/// followed by `/skill:<name>` rows in `triggerRows`.
public enum ComposerSlashCommandCatalog {
    public static func commands(_ context: ComposerSlashContext) -> [ComposerSlashCommand] {
        var result: [ComposerSlashCommand] = [
            ComposerSlashCommand(name: "model", description: GoatL10n.sourceText("Switch model"), action: .openModelPicker),
        ]
        if context.canOpenStatus {
            result.append(ComposerSlashCommand(name: "status", description: GoatL10n.sourceText("Show session status"), action: .openStatus))
        }
        let offersBoard = context.hasThread && context.canOpenBoard
        if offersBoard {
            result.append(ComposerSlashCommand(name: "board", description: GoatL10n.sourceText("Open the board"), action: .openBoard))
        }
        if context.offersSecret {
            result.append(ComposerSlashCommand(name: "secret", description: SecretVaultL10n.pick("비공개 키 추가", "Add a private key"), action: .addSecret))
        }
        if ComposerPlanMode.isEnabled && context.providerOffersPlan {
            result.append(
                ComposerSlashCommand(name: "plan", description: GoatL10n.sourceText("Switch to plan mode"), action: .setInteractionMode(.plan))
            )
            result.append(
                ComposerSlashCommand(
                    name: "default",
                    description: GoatL10n.sourceText("Switch to default mode"),
                    action: .setInteractionMode(.build)
                )
            )
        }
        if context.atMessageStart {
            if context.sideChatAllowed {
                result.append(ComposerSlashCommand(name: "side", description: GoatL10n.sourceText("Ask a side question"), action: .insert("/side ")))
                result.append(ComposerSlashCommand(name: "btw", description: GoatL10n.sourceText("Same as /side"), action: .insert("/btw ")))
            }
            if context.offersFork {
                result.append(ComposerSlashCommand(name: "fork", description: GoatL10n.sourceText("Fork this thread"), action: .fork))
            }
            if context.canClear {
                result.append(
                    ComposerSlashCommand(
                        name: "clear",
                        description: GoatL10n.sourceText("Clear context and start a fresh session"),
                        action: .clear
                    )
                )
            }
        }
        let offersClear = context.atMessageStart && context.canClear
        let builtInNames = Set(result.map { $0.name.lowercased() })
        let visibleSkillNames = Set(
            context.skills
                .filter(\.isMenuEligible)
                .map { $0.name.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }
        )
        // Providers expand commands only at the start of a message (RN use-composer-command-menu.ts:228-230).
        if context.atMessageStart {
            var seenProvider = Set<String>()
            for command in context.providerCommands {
                let lower = command.name.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                guard !lower.isEmpty, seenProvider.insert(lower).inserted else { continue }
                if lower == "compact" && !context.hasCompactableConversation { continue }
                if lower == "fork" && context.reservesFork { continue }
                if lower == "clear" && offersClear { continue }
                if lower == "board" && offersBoard { continue }
                if builtInNames.contains(lower) { continue }
                if visibleSkillNames.contains(lower) { continue }
                result.append(
                    ComposerSlashCommand(name: command.name, description: command.description, action: .insert("/\(command.name) "))
                )
            }
        }
        return result
    }

    /// Filters and ranks for the typed query (RN `use-composer-command-menu.ts:302-313`): empty keeps order,
    /// otherwise score descending then original index.
    public static func matches(_ context: ComposerSlashContext, query: String) -> [ComposerSlashCommand] {
        let all = commands(context)
        let normalized = normalize(query)
        guard !normalized.isEmpty else { return all }
        return all.enumerated()
            .compactMap { index, command in
                score(name: command.name, description: command.description, query: query).map { (command, $0, index) }
            }
            .sorted { $0.1 != $1.1 ? $0.1 > $1.1 : $0.2 < $1.2 }
            .map(\.0)
    }

    /// Full `/` trigger rows combining ranked built-in + provider commands with `/skill:<name>` rows
    /// (RN `use-composer-command-menu.ts:694-738` & `ComposerTriggerRanking.swift:183-218`).
    public static func triggerRows(
        _ context: ComposerSlashContext,
        query: String,
        locale: Locale = GoatL10n.activeLocale
    ) -> [ComposerTriggerRow] {
        let normalizedQuery = normalize(query)
        let matchedCommands = matches(context, query: query)
        let commandRows = matchedCommands.map(triggerRow(for:))

        let eligibleSkills = context.skills.filter(\.isMenuEligible)
        guard !eligibleSkills.isEmpty else { return commandRows }

        let skillQuery: String
        if normalizedQuery == "skill" {
            skillQuery = ""
        } else if normalizedQuery.hasPrefix("skill:") {
            skillQuery = String(normalizedQuery.dropFirst("skill:".count))
                .trimmingCharacters(in: .whitespacesAndNewlines)
        } else {
            skillQuery = normalizedQuery
        }

        let matchedSkills: [ComposerSkillEntry]
        if skillQuery.isEmpty {
            matchedSkills = eligibleSkills
        } else {
            matchedSkills = eligibleSkills.compactMap { skill -> (ComposerSkillEntry, Double)? in
                let candidate = skill.triggerCandidate(locale: locale)
                let secondary = candidate.subtitle.map { [($0, 0.6)] } ?? []
                guard let match = scoreTriggerCandidate(
                    query: skillQuery,
                    primary: skill.name,
                    aliases: candidate.aliases,
                    secondary: secondary
                ) else {
                    return nil
                }
                return (skill, 100 * match + 6)
            }
            .sorted { $0.1 == $1.1 ? $0.0.name < $1.0.name : $0.1 > $1.1 }
            .map(\.0)
        }

        func skillRow(_ skill: ComposerSkillEntry) -> ComposerTriggerRow {
            let description = skill.localizedDescription(locale: locale)
            return ComposerTriggerRow(
                id: "skill:\(skill.name)",
                section: ComposerTriggerHeader.skills.title(locale),
                title: "/skill:\(skill.name)",
                subtitle: description?.isEmpty == false ? description : nil,
                symbol: "cube",
                action: .insert("$\(skill.name)"),
                trailingBadge: skill.localizedScopeBadge(locale: locale)
            )
        }

        var rows = commandRows + matchedSkills.map(skillRow)
        if !normalizedQuery.isEmpty,
           normalizedQuery != "skill",
           !normalizedQuery.hasPrefix("skill:"),
           "skill".hasPrefix(normalizedQuery) {
            let seen = Set(matchedSkills.map(\.id))
            rows += eligibleSkills.filter { !seen.contains($0.id) }.map(skillRow)
        }
        return rows
    }

    /// RN `scoreMobileSlashCommand` (`composerTriggerParity.ts:738-749`): name first, description at >= 2
    /// characters weighted 0.45.
    public static func score(name: String, description: String, query: String) -> Double? {
        let normalized = normalize(query)
        guard !normalized.isEmpty else { return 1 }
        func scoreToken(_ token: String) -> Double? {
            var best = scoreField(name, token: token)
            if normalized.count >= 2, !description.isEmpty, let secondary = scoreField(description, token: token) {
                let weighted = secondary * 0.45
                if best == nil || weighted > best! { best = weighted }
            }
            return best
        }
        let tokens = normalized.split(separator: " ").map(String.init)
        guard tokens.count > 1 else { return scoreToken(normalized) }
        let phrase = scoreToken(normalized)
        var sum = 0.0
        for token in tokens {
            guard let value = scoreToken(token) else { return nil }
            sum += value
        }
        let average = sum / Double(tokens.count) * 0.94
        return phrase.map { max($0, average) } ?? average
    }

    static func normalize(_ query: String) -> String {
        var trimmed = Substring(query.trimmingCharacters(in: .whitespacesAndNewlines))
        while trimmed.first == "/" { trimmed = trimmed.dropFirst() }
        return fold(String(trimmed))
            .split(whereSeparator: { $0.isWhitespace })
            .joined(separator: " ")
    }

    static func fold(_ text: String) -> String {
        text.folding(options: [.diacriticInsensitive, .caseInsensitive], locale: nil).precomposedStringWithCanonicalMapping
    }

    static func scoreField(_ raw: String, token: String) -> Double? {
        let folded = fold(raw)
        guard !folded.isEmpty else { return nil }
        if isHangulChoseongQuery(token) {
            let query = token.replacingOccurrences(of: " ", with: "")
            let choseong = hangulChoseong(raw).replacingOccurrences(of: " ", with: "")
            if choseong == query { return 0.92 }
            if choseong.hasPrefix(query) { return 0.84 }
            if choseong.contains(query) { return 0.72 }
            return nil
        }
        if folded == token { return 1.0 }
        if folded.hasPrefix(token) { return 0.92 }
        var best: Double?
        if let range = folded.range(of: token) {
            let boundary = range.lowerBound == folded.startIndex
                || folded[folded.index(before: range.lowerBound)].isWhitespace
                || "-_/.:".contains(folded[folded.index(before: range.lowerBound)])
            best = boundary ? 0.82 : 0.62
        } else if let skipped = subsequenceGap(folded, token) {
            best = max(0.25, 0.5 - Double(skipped) * 0.005)
        }
        let acronym = String(raw.split(whereSeparator: { $0.isWhitespace || "-_/.".contains($0) }).compactMap(\.first))
        if acronym.count >= 2, fold(acronym).hasPrefix(token) {
            best = max(best ?? 0, 0.78)
        }
        return best
    }

    private static func subsequenceGap(_ value: String, _ token: String) -> Int? {
        var skipped = 0
        var iterator = token.makeIterator()
        var next = iterator.next()
        for character in value {
            guard let wanted = next else { break }
            if character == wanted { next = iterator.next() } else { skipped += 1 }
        }
        return next == nil ? skipped : nil
    }

    private static let choseongTable: [Character] = Array("ㄱㄲㄴㄷㄸㄹㅁㅂㅃㅅㅆㅇㅈㅉㅊㅋㅌㅍㅎ")

    static func isHangulChoseongQuery(_ token: String) -> Bool {
        let compact = token.replacingOccurrences(of: " ", with: "")
        return !compact.isEmpty && compact.allSatisfy { choseongTable.contains($0) }
    }

    static func hangulChoseong(_ text: String) -> String {
        String(text.precomposedStringWithCanonicalMapping.map { character -> Character in
            guard let scalar = character.unicodeScalars.first, character.unicodeScalars.count == 1,
                  (0xAC00...0xD7A3).contains(scalar.value) else { return character }
            return choseongTable[Int(scalar.value - 0xAC00) / 588]
        })
    }

    /// Maps a catalog command to a `ComposerTriggerRow` for `ComposerTriggerMenuView` (`kind: .slashCommand`).
    public static func triggerRow(for command: ComposerSlashCommand) -> ComposerTriggerRow {
        let action: ComposerTriggerAction
        switch command.action {
        case .insert(let text):
            let trimmed = text.hasSuffix(" ") ? String(text.dropLast()) : text
            action = .insert(trimmed)
        case .openModelPicker, .openStatus, .openBoard, .setInteractionMode, .fork, .clear, .addSecret:
            action = .clearToken(command: command.name)
        }
        return ComposerTriggerRow(
            id: "slash:\(command.name)",
            section: nil,
            title: command.label,
            subtitle: command.description.isEmpty ? nil : command.description,
            symbol: "terminal",
            action: action
        )
    }
}

/// Mounts `ComposerTriggerMenuView` above the capsule while a `/` trigger is active at the editor caret
/// (RN `ComposerCommandPopover.tsx:397-488`, `use-composer-command-menu.ts:155-313,694-738`).
struct ComposerSlashMenu: View {
    @Environment(\.locale) private var locale
    @Bindable var viewModel: ThreadDetailViewModel
    let skillCatalog: ComposerSkillCatalogController
    let cursorUTF16: Int
    let onOpenStatus: (() -> Void)?
    let onOpenBoard: (() -> Void)?
    let onFork: (() -> Void)?
    let onClear: (() -> Void)?
    let onApplyCursor: (Int) -> Void
    @State private var dismissedStart: Int?

    private var trigger: ComposerTrigger? {
        viewModel.slashTrigger(cursorUTF16: cursorUTF16)
    }

    private var context: ComposerSlashContext {
        var context = viewModel.slashContext(
            canOpenStatus: onOpenStatus != nil,
            canOpenBoard: onOpenBoard != nil,
            offersFork: onFork != nil,
            canClear: onClear != nil && viewModel.connection.phase == .connected,
            cursorUTF16: cursorUTF16,
            skills: skillCatalog.skills
        )
        context.offersSecret = viewModel.editingQueuedEntry == nil && !viewModel.isDemoMode
        return context
    }

    var body: some View {
        Group {
            if let trigger, trigger.rangeStart != dismissedStart {
                let commands = ComposerSlashCommandCatalog.matches(context, query: trigger.query)
                let rows = ComposerSlashCommandCatalog.triggerRows(context, query: trigger.query, locale: locale)
                ComposerTriggerMenuView(
                    kind: .slashCommand,
                    rows: rows,
                    emptyMessage: composerTriggerEmptyMessage(
                        kind: .slashCommand,
                        isLoading: false,
                        query: trigger.query
                    ),
                    onSelect: { row in
                        if row.id.hasPrefix("skill:") {
                            let applied = applyComposerTriggerAction(row.action, trigger: trigger, text: viewModel.composerText)
                            onApplyCursor(viewModel.applyComposerText(applied.text, cursorUTF16: applied.cursorUTF16))
                            return
                        }
                        guard let command = commands.first(where: { "slash:\($0.name)" == row.id }) else { return }
                        let applied = viewModel.applySlashCommand(command, cursorUTF16: cursorUTF16)
                        onApplyCursor(applied.cursorUTF16)
                        switch applied.action {
                        case .openStatus?: onOpenStatus?()
                        case .openBoard?: onOpenBoard?()
                        case .fork?: onFork?()
                        case .clear?: onClear?()
                        default: break
                        }
                    },
                    onDismiss: { dismissedStart = trigger.rangeStart }
                )
                .task(id: "\(viewModel.resolvedComposerEnvironmentID)::\(viewModel.resolvedWorkspaceRoot ?? "")::\(trigger.rangeStart)") {
                    await skillCatalog.ensureLoaded(for: viewModel)
                }
            }
        }
        .onChange(of: trigger?.rangeStart) { _, start in
            if start != dismissedStart { dismissedStart = nil }
        }
    }
}
