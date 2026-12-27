import SwiftUI

struct SettingsBotApiHost: View {
    @State private var model: SettingsBotApiModel
    init(makeModel: () -> SettingsBotApiModel) { _model = State(initialValue: makeModel()) }
    var body: some View { SettingsBotApiSection(model: model).task { await model.refresh() } }
}

/// Whether outside programs can message a bot, its key and its recent calls (Web `settings/bot/BotApiCard.tsx`).
struct SettingsBotApiSection: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var environmentLocale
    @Bindable var model: SettingsBotApiModel
    @State private var callsOpen = false

    private var locale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale) }

    var body: some View {
        if model.hasNoBots {
            EmptyView()
        } else {
            section
                // Another bot's calls load when the person opens them.
                .onChange(of: model.selectedID) { _, _ in callsOpen = false }
        }
    }

    private var section: some View {
        Section {
            if model.bots.count > 1 {
                Picker(SettingsBotApiCopy.bot(locale), selection: Binding(
                    get: { model.selectedID ?? "" }, set: { id in Task { await model.select(id) } }
                )) {
                    ForEach(model.bots) { Text($0.name).tag($0.id) }
                }
            }
            if let status = model.status {
                row(SettingsBotApiCopy.state(locale), status.enabled ? SettingsBotApiCopy.enabled(locale) : SettingsBotApiCopy.off(locale))
                if status.enabled { details(status) } else { note(SettingsBotApiCopy.offSummary(locale)) }
            } else if let error = model.statusError {
                Text(displayError(error)).foregroundStyle(palette.danger.color)
                Button(GoatL10n.string(.actionRetry, locale: locale)) { Task { await model.refresh() } }
            } else {
                note(SettingsBotApiCopy.loading(locale))
            }
        } header: {
            Text(SettingsBotApiCopy.title(locale))
        } footer: {
            Text(SettingsBotApiCopy.description(locale) + " " + SettingsBotApiCopy.readOnlyNote(locale))
        }
    }

    @ViewBuilder
    private func details(_ status: BotApiStatusRecord) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            row(SettingsBotApiCopy.key(locale), status.keyHint.map { $0 + "…" } ?? "")
            note([
                SettingsBotApiCopy.generation(status.keyGeneration, locale),
                status.issuedAt.map { SettingsBotApiCopy.issued(SettingsBotApiCopy.time($0, locale), locale) },
            ].compactMap { $0 }.joined(separator: " · "))
        }
        VStack(alignment: .leading, spacing: 4) {
            row(SettingsBotApiCopy.ownerTitle(locale), status.actsAsOwner ? SettingsBotApiCopy.on(locale) : SettingsBotApiCopy.off(locale))
            note(SettingsBotApiCopy.ownerDetail(status.actsAsOwner, locale))
        }
        DisclosureGroup(SettingsBotApiCopy.calls(locale), isExpanded: $callsOpen) { calls }
            .onChange(of: callsOpen) { _, open in
                if open, model.attempts == nil { Task { await model.refreshAttempts() } }
            }
    }

    @ViewBuilder
    private var calls: some View {
        if let error = model.attemptsError { Text(displayError(error)).foregroundStyle(palette.danger.color) }
        if let attempts = model.attempts {
            if attempts.isEmpty { note(SettingsBotApiCopy.callsEmpty(locale)) }
            ForEach(Array(attempts.enumerated()), id: \.offset) { _, attempt in call(attempt) }
        }
        Button(model.attemptsLoading ? SettingsBotApiCopy.loading(locale) : SettingsBotApiCopy.refresh(locale)) {
            Task { await model.refreshAttempts() }
        }
        .disabled(model.attemptsLoading)
    }

    private func call(_ attempt: BotApiAttemptRecord) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            row("\(attempt.status) · \(SettingsBotApiCopy.code(attempt.code, locale))", SettingsBotApiCopy.time(attempt.at, locale))
            let marks = [
                attempt.asOwner ? SettingsBotApiCopy.asOwner(locale) : nil,
                attempt.count > 1 ? SettingsBotApiCopy.merged(attempt.count, locale) : nil,
            ].compactMap { $0 }
            if !marks.isEmpty { note(marks.joined(separator: " · ")) }
            if let preview = attempt.preview { note(preview) }
            if let reason = attempt.reason { note(reason) }
        }
        .accessibilityElement(children: .combine)
    }

    private func displayError(_ error: String) -> String {
        SettingsBotSentence.text(error, locale: locale)
    }

    private func row(_ label: String, _ value: String) -> some View {
        HStack(alignment: .firstTextBaseline) {
            Text(label)
            Spacer()
            Text(value).foregroundStyle(palette.foregroundMuted.color)
        }
    }

    private func note(_ text: String) -> some View {
        Text(text).font(.footnote).foregroundStyle(palette.foregroundMuted.color).fixedSize(horizontal: false, vertical: true)
    }
}
