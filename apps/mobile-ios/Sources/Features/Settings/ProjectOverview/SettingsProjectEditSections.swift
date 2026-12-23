import SwiftUI

/// The sheet a project edit opens.
enum SettingsProjectEditSheet: Identifiable {
    case icon
    case model(SettingsProjectOverviewMember)
    case script(SettingsProjectOverviewMember, SettingsProjectScriptRecord?)
    case folder(SettingsProjectOverviewMember, SettingsProjectFolderSheet.Purpose)

    var id: String {
        switch self {
        case .icon: "icon"
        case .model(let member): "model:\(member.id)"
        case .script(let member, let script): "script:\(member.id):\(script?.id ?? "")"
        case .folder(let member, let purpose): "folder:\(member.id):\(purpose.rawValue)"
        }
    }
}

/// A removal the person has to confirm.
enum SettingsProjectEditRemoval {
    case script(SettingsProjectOverviewMember, SettingsProjectScriptRecord)
    case folder(SettingsProjectOverviewMember, SettingsProjectMemberRoot)

    var title: String {
        switch self {
        case .script(_, let script): SettingsProjectEditL10n.deleteActionQuestion(script.name)
        case .folder: SettingsProjectEditL10n.removeFolderQuestion
        }
    }

    var message: String {
        switch self {
        case .script: SettingsProjectEditL10n.deleteActionDetail
        case .folder(_, let root): root.path + "\n" + SettingsProjectEditL10n.removeFolderDetail
        }
    }

    var confirm: String {
        switch self {
        case .script: SettingsProjectEditL10n.delete
        case .folder: SettingsProjectEditL10n.remove
        }
    }
}

/// Defaults and folders of each shown checkout (web WorkspaceDefaults and TaskFolder cards).
struct SettingsProjectEditSections: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var model: SettingsProjectOverviewModel
    @Binding var sheet: SettingsProjectEditSheet?
    @Binding var removal: SettingsProjectEditRemoval?

    private var editing: SettingsProjectEditingModel { model.editing }

    var body: some View {
        let members = model.editableMembers
        ForEach(members) { member in
            let suffix = members.count > 1 ? " · \(model.environment(for: member.environmentID)?.label ?? "")" : ""
            if let record = editing.record(for: member) {
                defaults(member, record, suffix: suffix)
                folders(member, record, suffix: suffix)
            } else if let error = editing.loadErrors[member.environmentID] {
                Section(SettingsProjectEditL10n.defaults + suffix) {
                    VStack(alignment: .leading, spacing: 8) {
                        Text(SettingsProjectEditL10n.loadFailed).foregroundStyle(palette.foreground.color)
                        SettingsSectionErrorBanner(text: error)
                        Button(SettingsProjectEditL10n.tryAgain) { Task { await editing.load(members) } }.buttonStyle(.settingsRowAction)
                    }
                    .listRowBackground(palette.groupedCard.color)
                }
            }
        }
    }

    private func defaults(_ member: SettingsProjectOverviewMember, _ record: SettingsProjectRecord, suffix: String) -> some View {
        Section {
            Button { sheet = .model(member) } label: {
                valueRow(SettingsProjectEditL10n.defaultModel, editing.modelName(for: member))
            }
            .buttonStyle(.plain)
            Picker(SettingsProjectEditL10n.workspaceMode, selection: Binding(
                get: { record.threadEnvMode }, set: { mode in Task { await editing.save(.threadEnvMode(mode), member: member) } }
            )) {
                Text(SettingsProjectEditL10n.envAutomatic).tag(ProjectThreadEnvMode.inherit)
                Text(SettingsProjectEditL10n.envLocal).tag(ProjectThreadEnvMode.local)
                Text(SettingsProjectEditL10n.envWorktree).tag(ProjectThreadEnvMode.worktree)
            }
            Toggle(isOn: Binding(get: { record.autoPull }, set: { on in Task { await editing.save(.autoPull(on), member: member) } })) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(SettingsProjectEditL10n.autoPull).foregroundStyle(palette.foreground.color)
                    Text(SettingsProjectEditL10n.autoPullDetail).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                }
            }
            Button { sheet = .folder(member, .projectFolder) } label: {
                valueRow(SettingsProjectEditL10n.projectFolder, record.workspaceRoot)
            }
            .buttonStyle(.plain)
            .disabled(!record.memberRoots.isEmpty && !model.canEditActions(member))
            .accessibilityHint(SettingsProjectEditL10n.changeFolder)
            if sheet == nil, let error = editing.errors[member.id] { SettingsSectionErrorBanner(text: error) }
        } header: {
            Text(SettingsProjectEditL10n.defaults + suffix)
        }
        .disabled(editing.isSaving(member))
        .listRowBackground(palette.groupedCard.color)
    }

    private func folders(_ member: SettingsProjectOverviewMember, _ record: SettingsProjectRecord, suffix: String) -> some View {
        Section(SettingsProjectEditL10n.memberFolders + suffix) {
            if record.memberRoots.isEmpty {
                Text(SettingsProjectEditL10n.memberFoldersEmpty).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
            }
            ForEach(record.memberRoots) { root in
                HStack(spacing: 12) {
                    Image(systemName: "folder").foregroundStyle(palette.icon.color).frame(width: 24).accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(root.label.isEmpty ? root.path : root.label).foregroundStyle(palette.foreground.color)
                        Text(root.isPrimary ? "\(SettingsProjectEditL10n.projectFolder) · \(root.path)" : root.path)
                            .font(.footnote)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(2)
                            .truncationMode(.middle)
                    }
                    Spacer(minLength: 8)
                    if !root.isPrimary, model.canEditActions(member) {
                        Button { removal = .folder(member, root) } label: {
                            Image(systemName: "minus.circle")
                                .foregroundStyle(palette.danger.color)
                                .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.borderless)
                        .accessibilityLabel(SettingsProjectEditL10n.removeNamed(root.label.isEmpty ? root.path : root.label))
                    }
                }
            }
            if model.canEditActions(member) {
                Button { sheet = .folder(member, .addMember) } label: {
                    Label(SettingsProjectEditL10n.addFolder, systemImage: "plus").foregroundStyle(palette.foreground.color)
                }
            }
        }
        .disabled(editing.isSaving(member))
        .listRowBackground(palette.groupedCard.color)
    }

    private func valueRow(_ title: String, _ value: String) -> some View {
        HStack(spacing: 8) {
            Text(title).foregroundStyle(palette.foreground.color)
            Spacer(minLength: 8)
            Text(value).foregroundStyle(palette.foregroundMuted.color).lineLimit(1).truncationMode(.middle)
            Image(systemName: "chevron.right")
                .font(.footnote.weight(.semibold))
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
        }
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .contentShape(Rectangle())
    }
}

/// Presents the edit sheets and the removal question of the page.
struct SettingsProjectEditPresentation: ViewModifier {
    let model: SettingsProjectOverviewModel
    @Binding var sheet: SettingsProjectEditSheet?
    @Binding var removal: SettingsProjectEditRemoval?

    func body(content: Content) -> some View {
        content
            .sheet(item: $sheet) { item in
                switch item {
                case .icon:
                    SettingsProjectIconSheet(model: model.editing, members: model.editableMembers, title: model.displayName)
                case .model(let member):
                    SettingsProjectModelSheet(model: model.editing, member: member)
                case .script(let member, let script):
                    SettingsProjectScriptSheet(model: model.editing, member: member, script: script)
                case .folder(let member, let purpose):
                    if let environment = model.environment(for: member.environmentID) {
                        SettingsProjectFolderSheet(model: model.editing, member: member, environment: environment, purpose: purpose)
                    }
                }
            }
            .alert(removal?.title ?? "", isPresented: Binding(get: { removal != nil }, set: { if !$0 { removal = nil } }), presenting: removal) { item in
                Button(item.confirm, role: .destructive) {
                    Task {
                        switch item {
                        case .script(let member, let script): await model.editing.deleteScript(id: script.id, member: member)
                        case .folder(let member, let root): await model.editing.removeFolder(id: root.id, member: member)
                        }
                    }
                }
                Button(SettingsProjectEditL10n.cancel, role: .cancel) {}
            } message: { item in
                Text(item.message)
            }
    }
}
