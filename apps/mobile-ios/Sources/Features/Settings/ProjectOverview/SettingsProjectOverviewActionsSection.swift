import SwiftUI

/// RN `ProjectActionsSettings.tsx:89-288`. A checkout's own actions are also added, edited and deleted here
/// (web ProjectScriptsCard). Its member folders have a section of their own.
struct SettingsProjectOverviewActionsSection: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsProjectOverviewModel
    @Binding var sheet: SettingsProjectEditSheet?
    @Binding var removal: SettingsProjectEditRemoval?

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        let members = model.selectedMembers
        let presentations = members.compactMap { model.actionsPresentation(for: $0) }
        Section(GoatL10n.sourceText("Actions", locale: effectiveLocale)) {
            ForEach(Array(presentations.enumerated()), id: \.element.member.id) { _, item in
                checkoutActions(item, showCheckout: members.count > 1)
                    .listRowBackground(palette.groupedCard.color)
            }
        }
    }

    @ViewBuilder
    private func checkoutActions(
        _ item: SettingsProjectOverviewActionsPresentation,
        showCheckout: Bool
    ) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            if showCheckout {
                VStack(alignment: .leading, spacing: 2) {
                    Text(item.environment.label)
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                    Text(item.member.workspaceRoot)
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(2)
                }
            }

            if item.optedOut {
                Text(GoatL10n.sourceText("Actions are turned off for this project. Repository setup and inherited actions do not run here.", locale: effectiveLocale))
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
            } else if item.effectiveScripts.isEmpty {
                Text(item.notice ?? GoatL10n.sourceText("No actions.", locale: effectiveLocale))
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
            } else {
                VStack(alignment: .leading, spacing: 8) {
                    ForEach(item.effectiveScripts) { script in
                        scriptRow(script, member: item.member, sourceLabel: item.sourceLabel)
                    }
                }
            }

            if canEdit(item.member) {
                Button { sheet = .script(item.member, nil) } label: {
                    Label(SettingsProjectEditL10n.addAction, systemImage: "plus")
                        .foregroundStyle(palette.foreground.color)
                        .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                }
                .disabled(model.editing.isSaving(item.member))
            }

            if item.optedOut {
                actionButton(
                    title: GoatL10n.sourceText("Use inherited actions", locale: effectiveLocale),
                    description: item.refusal ?? GoatL10n.sourceText("Removes this project's empty action list so inherited actions run again.", locale: effectiveLocale),
                    disabled: item.refusal != nil || item.isSaving,
                    loading: item.isSaving
                ) {
                    let member = item.member
                    Task { await model.updateActions(for: member, change: .inherit) }
                }
            } else if item.canTurnOff {
                actionButton(
                    title: GoatL10n.sourceText("Turn off actions for this project", locale: effectiveLocale),
                    description: item.refusal ?? GoatL10n.sourceText("Saves an empty action list for this project, so repository setup and inherited actions stop running here.", locale: effectiveLocale),
                    disabled: item.refusal != nil || item.isSaving,
                    loading: item.isSaving
                ) {
                    let member = item.member
                    Task { await model.updateActions(for: member, change: .turnOff) }
                }
            }

            if let error = item.error {
                SettingsSectionErrorBanner(text: error)
            }
        }
        .padding(.vertical, 4)
        .buttonStyle(.settingsRowAction)
    }

    private func canEdit(_ member: SettingsProjectOverviewMember) -> Bool {
        model.canEditActions(member) && model.editing.record(for: member) != nil
    }

    private func scriptRow(
        _ script: SettingsProjectActionScript,
        member: SettingsProjectOverviewMember,
        sourceLabel: String
    ) -> some View {
        let memberID = member.id
        let expanded = model.isScriptExpanded(memberID: memberID, scriptID: script.id)
        return VStack(alignment: .leading, spacing: 6) {
            Button {
                model.toggleScriptExpanded(memberID: memberID, scriptID: script.id)
            } label: {
                HStack(alignment: .center, spacing: 10) {
                    Image(systemName: "terminal")
                        .font(.body)
                        .foregroundStyle(palette.icon.color)
                        .frame(width: 22)
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(script.menuLabel)
                            .font(.body)
                            .foregroundStyle(palette.foreground.color)
                        Text(sourceLabel)
                            .font(.footnote)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    Spacer(minLength: 8)
                    Image(systemName: expanded ? "chevron.up" : "chevron.down")
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(palette.iconMuted.color)
                        .accessibilityHidden(true)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            if expanded {
                Text(script.command)
                    .font(.caption.monospaced())
                    .foregroundStyle(palette.foregroundMuted.color)
                    .textSelection(.enabled)
                    .padding(10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(palette.recessedTray.color, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                // Repository actions come from goat.json and are not in the project's own list.
                if canEdit(member), let record = model.editing.record(for: member)?.scripts.first(where: { $0.id == script.id }) {
                    HStack(spacing: 20) {
                        Button(SettingsProjectEditL10n.edit) { sheet = .script(member, record) }
                        Button(SettingsProjectEditL10n.delete) { removal = .script(member, record) }
                            .foregroundStyle(palette.danger.color)
                    }
                    .font(.subheadline.weight(.medium))
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .disabled(model.editing.isSaving(member))
                }
            }
        }
    }

    private func actionButton(
        title: String,
        description: String,
        disabled: Bool,
        loading: Bool,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            HStack(alignment: .center, spacing: 10) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(title)
                        .font(.body)
                        .foregroundStyle(disabled ? palette.foregroundMuted.color : palette.foreground.color)
                    Text(description)
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .multilineTextAlignment(.leading)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 8)
                if loading {
                    ProgressView()
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .disabled(disabled)
    }
}
