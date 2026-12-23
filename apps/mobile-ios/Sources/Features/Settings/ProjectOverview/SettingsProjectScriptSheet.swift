import SwiftUI

/// Adds or edits one project action (web ProjectScriptEditor).
struct SettingsProjectScriptSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    let model: SettingsProjectEditingModel
    let member: SettingsProjectOverviewMember
    let script: SettingsProjectScriptRecord?
    @State private var draft: SettingsProjectScriptDraft

    init(model: SettingsProjectEditingModel, member: SettingsProjectOverviewMember, script: SettingsProjectScriptRecord?) {
        self.model = model
        self.member = member
        self.script = script
        _draft = State(initialValue: script.map(SettingsProjectScriptDraft.init) ?? SettingsProjectScriptDraft())
    }

    var body: some View {
        NavigationStack {
            Form {
                if let error = model.errors[member.id] {
                    Section { SettingsSectionErrorBanner(text: error) }
                }
                Section {
                    TextField(SettingsProjectEditL10n.name, text: $draft.name)
                    TextField(SettingsProjectEditL10n.command, text: $draft.command, axis: .vertical)
                        .font(.body.monospaced())
                        .lineLimit(2...8)
                        .settingsProjectCodeInput()
                    Picker(SettingsProjectEditL10n.icon, selection: $draft.icon) {
                        ForEach(SettingsProjectScriptDraft.icons, id: \.self) { icon in
                            Label(SettingsProjectEditL10n.scriptIcon(icon), systemImage: Self.symbol(icon)).tag(icon)
                        }
                    }
                }
                Section(SettingsProjectEditL10n.triggers) {
                    Toggle(SettingsProjectEditL10n.runOnWorktreeCreate, isOn: $draft.runOnWorktreeCreate)
                    if draft.runOnWorktreeCreate {
                        moves(\.runOnWorktreeCreate, SettingsProjectEditL10n.setupMoves)
                        Toggle(SettingsProjectEditL10n.waitForSetup, isOn: $draft.waitForSetup)
                    }
                    Toggle(SettingsProjectEditL10n.runOnSettle, isOn: $draft.runOnSettle)
                    if draft.runOnSettle { moves(\.runOnSettle, SettingsProjectEditL10n.settleMoves) }
                    Toggle(SettingsProjectEditL10n.stopOnSettle, isOn: $draft.stopOnSettle)
                    Toggle(SettingsProjectEditL10n.runAsCheck, isOn: $draft.runAsCheck)
                    if draft.runAsCheck {
                        moves(\.runAsCheck, SettingsProjectEditL10n.checkMoves)
                        Toggle(SettingsProjectEditL10n.checkInShared, isOn: $draft.checkInSharedCheckout)
                    }
                }
                Section {
                    TextField(SettingsProjectEditL10n.previewURL, text: $draft.previewURL).settingsProjectCodeInput()
                    if draft.previewURL.trimmedNonEmpty != nil {
                        Toggle(SettingsProjectEditL10n.autoOpenPreview, isOn: $draft.autoOpenPreview)
                    }
                }
            }
            .disabled(model.isSaving(member))
            .settingsProjectSheet(
                script == nil ? SettingsProjectEditL10n.newAction : SettingsProjectEditL10n.editAction, palette: palette,
                saving: model.isSaving(member), canSave: draft.isComplete
            ) {
                Task { if await model.saveScript(draft, editingID: script?.id, original: script.map(SettingsProjectScriptDraft.init), member: member) { dismiss() } }
            }
        }
        .onAppear { model.clearError(member) }
    }

    /// Says which action loses the role before the person saves.
    @ViewBuilder
    private func moves(_ role: KeyPath<SettingsProjectScriptRecord, Bool>, _ text: (String) -> String) -> some View {
        if let owner = SettingsProjectScriptEdits.owner(of: role, besides: script?.id, in: model.record(for: member)?.scripts ?? []) {
            Text(text(owner.name)).font(.footnote).foregroundStyle(palette.foregroundMuted.color)
        }
    }

    static func symbol(_ icon: String) -> String {
        switch icon {
        case "test": "checkmark.circle"
        case "lint": "text.magnifyingglass"
        case "configure": "wrench"
        case "build": "hammer"
        case "debug": "ladybug"
        default: "play"
        }
    }
}

extension View {
    /// Commands, addresses and paths: no capitals, no corrections.
    @ViewBuilder
    func settingsProjectCodeInput() -> some View {
        #if os(iOS)
        self.autocorrectionDisabled().textInputAutocapitalization(.never)
        #else
        self.autocorrectionDisabled()
        #endif
    }
}
