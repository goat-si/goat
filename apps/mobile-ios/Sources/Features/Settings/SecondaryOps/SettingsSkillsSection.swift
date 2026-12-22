import SwiftUI

/// Built-in & Global Skills listing, scope filtering, search, rescan, and inspection section.
/// Embedded in Settings > Agent behavior and Settings > Paired hosts > Machine detail.
public struct SettingsSkillsSection: View {
    @Environment(\.goatPalette) private var palette
    @Bindable private var model: SettingsSkillsModel

    public init(model: SettingsSkillsModel) {
        self.model = model
    }

    public var body: some View {
        Section {
            if !model.allSkills.isEmpty {
                Picker("Skill scope", selection: $model.scopeFilter) {
                    ForEach(SettingsSkillsScopeFilter.allCases) { scope in
                        Text(scope.label).tag(scope)
                    }
                }
                .pickerStyle(.segmented)
                .listRowBackground(palette.card.color)

                HStack(spacing: 8) {
                    Image(systemName: "magnifyingglass")
                        .foregroundStyle(palette.iconMuted.color)
                        .accessibilityHidden(true)
                    TextField("Filter skills by name, slug, or plugin", text: $model.searchQuery)
                        .autocorrectionDisabled()
                        #if os(iOS)
                        .textInputAutocapitalization(.never)
                        #endif
                    if !model.searchQuery.isEmpty {
                        Button {
                            model.searchQuery = ""
                        } label: {
                            Image(systemName: "xmark.circle.fill")
                                .foregroundStyle(palette.iconMuted.color)
                        }
                        .buttonStyle(.settingsRowAction)
                        .accessibilityLabel("Clear skills filter")
                    }
                }
                .listRowBackground(palette.card.color)
            }

            if let error = model.errorMessage {
                VStack(alignment: .leading, spacing: 8) {
                    Text(error)
                        .font(.footnote)
                        .foregroundStyle(palette.danger.color)
                    Button("Retry") {
                        Task { await model.rescan() }
                    }
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(palette.foreground.color)
                    .buttonStyle(.settingsRowAction)
                    .disabled(model.isLoading)
                }
                .padding(.vertical, 4)
                .listRowBackground(palette.card.color)
            }

            if model.isLoading && model.allSkills.isEmpty {
                HStack(spacing: 10) {
                    ProgressView()
                    Text("Scanning skills on \(model.environmentLabel)…")
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .padding(.vertical, 4)
                .listRowBackground(palette.card.color)
            } else if model.filteredSkills.isEmpty {
                if model.errorMessage == nil || !model.allSkills.isEmpty {
                    Text(
                        model.allSkills.isEmpty
                            ? "No built-in or global skills found on \(model.environmentLabel). Tap Rescan to check again."
                            : "No skills match the current filter."
                    )
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .listRowBackground(palette.card.color)
                }
            } else {
                ForEach(model.filteredSkills) { skill in
                    skillRow(skill)
                        .listRowBackground(palette.card.color)
                }
            }
        } header: {
            HStack {
                Text("Built-in & global skills")
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .textCase(nil)
                Spacer()
                Button(model.isLoading ? "Scanning…" : "Rescan") {
                    Task { await model.rescan() }
                }
                .font(.footnote.weight(.medium))
                .foregroundStyle(palette.foreground.color)
                .disabled(model.isLoading)
                .textCase(nil)
            }
        } footer: {
            if !model.globalSkillsDir.isEmpty {
                Text("Global skills directory: \(model.globalSkillsDir)")
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
            } else {
                Text("Shows built-in skills and global skills installed on \(model.environmentLabel).")
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        }
        .task(id: model.environmentID) {
            if !model.hasLoadedOnce {
                await model.rescan()
            }
        }
        .sheet(item: Binding(
            get: { model.inspectedSkill },
            set: { if $0 == nil { model.dismissInspection() } }
        )) { skill in
            SettingsSkillDetailSheet(skill: skill) {
                model.dismissInspection()
            }
        }
    }

    private func skillRow(_ skill: GlobalSkillRecord) -> some View {
        let isBuiltIn = SettingsSkillsModel.isBuiltInScope(skill.scope)
        return Button {
            model.inspect(skill)
        } label: {
            HStack(alignment: .top, spacing: 12) {
                Image(systemName: isBuiltIn ? "hammer" : "puzzlepiece.extension")
                    .font(.body)
                    .foregroundStyle(palette.icon.color)
                    .frame(width: 24)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(skill.displayName ?? skill.name)
                            .font(.body.weight(.medium))
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(1)
                        Text(isBuiltIn ? "Built-in" : "Global")
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(palette.screen.color, in: Capsule())
                        if !skill.enabled {
                            Text("Off")
                                .font(.caption2.weight(.semibold))
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                    }
                    if let slug = skill.slug, !slug.isEmpty {
                        Text("$\(slug)")
                            .font(.caption.monospaced())
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    if let description = skill.description, !description.isEmpty {
                        Text(description)
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(2)
                    }
                }
                Spacer(minLength: 8)
                Image(systemName: "chevron.right")
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(skill.displayName ?? skill.name), \(isBuiltIn ? "Built-in" : "Global"), \(skill.enabled ? "Enabled" : "Disabled")")
    }
}

private struct SettingsSkillDetailSheet: View {
    @Environment(\.goatPalette) private var palette
    let skill: GlobalSkillRecord
    let onDismiss: () -> Void

    var body: some View {
        NavigationStack {
            List {
                Section {
                    detailRow("Name", value: skill.displayName ?? skill.name)
                    detailRow("Identifier", value: skill.name)
                    if let slug = skill.slug, !slug.isEmpty {
                        detailRow("Trigger", value: "$\(slug)")
                    }
                    detailRow("Scope", value: SettingsSkillsModel.isBuiltInScope(skill.scope) ? "Built-in" : skill.scope.capitalized)
                    detailRow("Status", value: skill.enabled ? "Enabled" : "Disabled")
                    if let plugin = skill.pluginName, !plugin.isEmpty {
                        detailRow("Plugin", value: plugin)
                    }
                } header: {
                    Text("Skill details")
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .textCase(nil)
                }

                if let description = skill.description, !description.isEmpty {
                    Section {
                        Text(description)
                            .font(.body)
                            .foregroundStyle(palette.foreground.color)
                            .listRowBackground(palette.card.color)
                    } header: {
                        Text("Description")
                            .font(.footnote.weight(.medium))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .textCase(nil)
                    }
                }

                if !skill.path.isEmpty {
                    Section {
                        Text(skill.path)
                            .font(.caption.monospaced())
                            .foregroundStyle(palette.foregroundMuted.color)
                            .textSelection(.enabled)
                            .listRowBackground(palette.card.color)
                    } header: {
                        Text("Location")
                            .font(.footnote.weight(.medium))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .textCase(nil)
                    }
                }
            }
            #if os(iOS)
            .listStyle(.insetGrouped)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .scrollContentBackground(.hidden)
            .background(palette.screen.color)
            .navigationTitle(skill.displayName ?? skill.name)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done", action: onDismiss)
                }
            }
        }
    }

    private func detailRow(_ title: String, value: String) -> some View {
        HStack {
            Text(title)
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
            Spacer(minLength: 12)
            Text(value)
                .font(.subheadline)
                .foregroundStyle(palette.foreground.color)
                .multilineTextAlignment(.trailing)
        }
        .listRowBackground(palette.card.color)
    }
}
