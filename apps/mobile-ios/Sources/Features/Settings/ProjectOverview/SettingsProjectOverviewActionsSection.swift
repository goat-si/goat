import SwiftUI

/// RN `ProjectActionsSettings.tsx:89-288` + `MobileProjectTaskFolderSecretsCard.tsx:31-125`.
struct SettingsProjectOverviewActionsSection: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var model: SettingsProjectOverviewModel

    var body: some View {
        let members = model.selectedMembers
        let presentations = members.compactMap { model.actionsPresentation(for: $0) }
        Section("Actions") {
            ForEach(Array(presentations.enumerated()), id: \.element.member.id) { _, item in
                checkoutActions(item, showCheckout: members.count > 1)
                    .listRowBackground(palette.groupedCard.color)
            }
            if !members.isEmpty {
                taskFolderCard(members: members)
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
                Text("Actions are turned off for this project. Repository setup and inherited actions do not run here.")
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
            } else if item.effectiveScripts.isEmpty {
                Text(item.notice ?? "No actions.")
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
            } else {
                VStack(alignment: .leading, spacing: 8) {
                    ForEach(item.effectiveScripts) { script in
                        scriptRow(script, memberID: item.member.id, sourceLabel: item.sourceLabel)
                    }
                }
            }

            if item.optedOut {
                actionButton(
                    title: "Use inherited actions",
                    description: item.refusal ?? "Removes this project's empty action list so inherited actions run again.",
                    disabled: item.refusal != nil || item.isSaving,
                    loading: item.isSaving
                ) {
                    let member = item.member
                    Task { await model.updateActions(for: member, change: .inherit) }
                }
            } else if item.canTurnOff {
                actionButton(
                    title: "Turn off actions for this project",
                    description: item.refusal ?? "Saves an empty action list for this project, so repository setup and inherited actions stop running here.",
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

    private func scriptRow(
        _ script: SettingsProjectActionScript,
        memberID: String,
        sourceLabel: String
    ) -> some View {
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

    private func taskFolderCard(members: [SettingsProjectOverviewMember]) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            VStack(alignment: .leading, spacing: 2) {
                Text("Task Folder & Secrets")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(palette.foreground.color)
                Text("\(members.count) attached folders")
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
            }
            ForEach(members) { member in
                Text(member.workspaceRoot)
                    .font(.caption.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .textSelection(.enabled)
                    .padding(.horizontal, 10)
                    .padding(.vertical, 8)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(palette.recessedTray.color, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            }
        }
        .padding(.vertical, 4)
    }
}
