import SwiftUI

struct SettingsBotToolsHost: View {
    @State private var model: SettingsBotToolsModel
    init(makeModel: () -> SettingsBotToolsModel) { _model = State(initialValue: makeModel()) }
    var body: some View {
        SettingsBotToolsSection(model: model)
            // Runs for every section of the page, so only the first one reads.
            .task { if model.snapshot == nil { await model.refresh() } }
            .onReceive(NotificationCenter.default.publisher(for: .goatLiveWorkspaceDidChange).receive(on: DispatchQueue.main)) { _ in
                guard model.snapshot != nil else { return }
                Task { await model.refresh() }
            }
    }
}

/// The tools each bot may use, and its cache time (web ToolsCard.tsx, FastRepliesCacheCard.tsx). A bot without limits is one
/// quiet row; its lists open from there.
struct SettingsBotToolsSection: View {
    let model: SettingsBotToolsModel
    @Environment(\.locale) private var locale

    var body: some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        if let snapshot = model.snapshot {
            Section(BotL10n.toolsTitle(locale)) {
                if snapshot.supportsTools {
                    ForEach(snapshot.bots) { bot in
                        DisclosureGroup(bot.name) {
                            ForEach(SettingsBotToolKind.allCases, id: \.self) {
                                SettingsBotToolRow(model: model, bot: bot, kind: $0, supportsExcept: snapshot.supportsExcept)
                            }
                        }
                    }
                } else {
                    Text(BotL10n.toolsUpdateNeeded(locale)).font(.footnote)
                }
                if let error = model.saveError ?? model.error { Text(SettingsBotSentence.text(error, locale: locale)).font(.footnote) }
            }
            if snapshot.supportsCache {
                Section {
                    ForEach(snapshot.bots) { bot in
                        Picker(bot.name, selection: Binding(
                            get: { bot.cacheWindow ?? 0 },
                            set: { minutes in Task { await model.setCacheWindow(minutes == 0 ? nil : minutes, botID: bot.id) } }
                        )) {
                            ForEach(Self.windows(including: bot.cacheWindow), id: \.self) { Text(BotL10n.cacheWindow($0, locale)).tag($0) }
                        }
                        .disabled(!model.canEdit)
                    }
                } header: {
                    Text(BotL10n.cacheTitle(locale))
                } footer: {
                    Text(BotL10n.cacheDetail(locale))
                }
            }
        } else if let error = model.error {
            Section(BotL10n.toolsTitle(locale)) {
                Text(SettingsBotSentence.text(error, locale: locale)).font(.footnote)
                Button(GoatL10n.string(.actionRetry, locale: locale)) { Task { await model.refresh() } }
            }
        } else {
            // Something has to be on the page for its task to run.
            Section(BotL10n.toolsTitle(locale)) { ProgressView() }
        }
    }

    /// The choices of Web, and a length someone set elsewhere.
    static func windows(including saved: Int?) -> [Int] {
        let offered = [0, 180, 360, 720, 1_440]
        guard let saved, !offered.contains(saved) else { return offered }
        return (offered + [saved]).sorted()
    }
}

/// One list of one bot. The sheet belongs to the row that was tapped, which is on screen.
private struct SettingsBotToolRow: View {
    let model: SettingsBotToolsModel
    let bot: SettingsBotToolsSnapshot.Bot
    let kind: SettingsBotToolKind
    let supportsExcept: Bool
    @Environment(\.locale) private var locale
    @State private var isEditing = false

    var body: some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale), isKnown = bot.tools.wire != nil
        Button {
            model.startEditing()
            isEditing = true
        } label: {
            VStack(alignment: .leading, spacing: 2) {
                Text(BotL10n.toolKind(kind, locale))
                Text(BotL10n.toolSelection(bot.tools[kind], locale: locale)).font(.footnote).lineLimit(2)
                if bot.tools[kind] == .unknown { Text(BotL10n.toolsUnknownForm(locale)).font(.footnote) }
            }
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
        }
        .disabled(!isKnown || (!model.canEdit && !isEditing))
        .sheet(isPresented: $isEditing) {
            SettingsBotToolsEditor(model: model, bot: bot, kind: kind, supportsExcept: supportsExcept)
        }
    }
}

/// One list: everything, only the named ones, or for skills everything but the named ones.
struct SettingsBotToolsEditor: View {
    enum Mode: Hashable { case all, only, except }

    let model: SettingsBotToolsModel
    let bot: SettingsBotToolsSnapshot.Bot
    let kind: SettingsBotToolKind
    let supportsExcept: Bool
    @Environment(\.dismiss) private var dismiss
    @Environment(\.locale) private var locale
    @State private var mode: Mode
    @State private var text: String
    @State private var asksToStopWork = false
    @State private var asksToDiscard = false
    /// The list this edit started from. The page behind keeps following the computer.
    @State private var original: SettingsBotToolSelection

    init(model: SettingsBotToolsModel, bot: SettingsBotToolsSnapshot.Bot, kind: SettingsBotToolKind, supportsExcept: Bool) {
        self.model = model
        self.bot = bot
        self.kind = kind
        self.supportsExcept = supportsExcept
        let saved = bot.tools[kind]
        let mode: Mode = switch saved {
        case .all, .unknown: .all
        case .names: .only
        case .except: .except
        }
        _mode = State(initialValue: mode)
        _original = State(initialValue: saved)
        _text = State(initialValue: saved.names.joined(separator: "\n"))
    }

    private var next: SettingsBotToolSelection {
        switch mode {
        case .all: .all
        case .only: .names(SettingsBotToolSelection.names(in: text))
        case .except: .except(SettingsBotToolSelection.names(in: text))
        }
    }

    var body: some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let problem = SettingsBotToolsModel.problem(next, locale: locale)
        NavigationStack {
            Form {
                Picker(BotL10n.toolKind(kind, locale), selection: $mode) {
                    Text(BotL10n.toolsAll(locale)).tag(Mode.all)
                    Text(BotL10n.toolsOnly(locale)).tag(Mode.only)
                    // A list set on the computer stays selectable even when the host says nothing about the form.
                    if kind == .skills, supportsExcept || mode == .except { Text(BotL10n.toolsAllBut(locale)).tag(Mode.except) }
                }
                if mode != .all {
                    Section {
                        TextEditor(text: $text)
                            .frame(minHeight: 160)
                            .autocorrectionDisabled()
                            #if os(iOS)
                            .textInputAutocapitalization(.never)
                            #endif
                            .accessibilityLabel(BotL10n.toolsOnePerLine(locale))
                    } footer: { Text(problem ?? BotL10n.toolsOnePerLine(locale)) }
                }
                Text(BotL10n.toolsLimitNote(locale)).font(.footnote)
                if let error = model.saveError { Text(SettingsBotSentence.text(error, locale: locale)).font(.footnote) }
            }
            .navigationTitle(bot.name)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(BotL10n.chatApprovalCancel(locale)) { if next == original { dismiss() } else { asksToDiscard = true } }
                        .disabled(model.isBusy)
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(BotL10n.toolsSave(locale)) {
                        if next.narrows(original, kind: kind) { asksToStopWork = true } else { save() }
                    }
                    .disabled(problem != nil || next == original || !model.canEdit)
                }
            }
            .confirmationDialog(BotL10n.toolsStopWarning(bot.name, locale), isPresented: $asksToStopWork, titleVisibility: .visible) {
                Button(BotL10n.toolsSave(locale), role: .destructive) { save() }
            }
        }
        .goatKeepsUnsavedText(next != original, isBusy: model.isBusy, asksToDiscard: $asksToDiscard) { dismiss() }
    }

    private func save() {
        Task {
            if await model.save(next, kind: kind, botID: bot.id, editedFrom: original) { return dismiss() }
            // After a refused save the page has the computer's list. Saving again replaces that one, knowingly.
            if let current = model.snapshot?.bots.first(where: { $0.id == bot.id })?.tools[kind] { original = current }
        }
    }
}
