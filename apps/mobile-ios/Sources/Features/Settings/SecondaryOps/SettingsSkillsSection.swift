import SwiftUI

/// Built-in & Global Skills listing, scope filtering, search, rescan, and inspection section.
/// Embedded in Settings > Agent behavior and Settings > Paired hosts > Machine detail.
public struct SettingsSkillsSection: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable private var model: SettingsSkillsModel

    public init(model: SettingsSkillsModel) {
        self.model = model
    }

    public var body: some View {
        Section {
            if !model.allSkills.isEmpty {
                Picker(GoatL10n.sourceText("Skill scope", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), selection: $model.scopeFilter) {
                    ForEach(SettingsSkillsScopeFilter.allCases) { scope in
                        Text(scope.label(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))).tag(scope)
                    }
                }
                .pickerStyle(.segmented)
                .listRowBackground(palette.card.color)

                HStack(spacing: 8) {
                    Image(systemName: "magnifyingglass")
                        .foregroundStyle(palette.iconMuted.color)
                        .accessibilityHidden(true)
                    TextField(GoatL10n.sourceText("Filter skills by name, slug, or plugin", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), text: $model.searchQuery)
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
                        .accessibilityLabel(GoatL10n.sourceText("Clear skills filter", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                    }
                }
                .listRowBackground(palette.card.color)
            }

            if let error = model.errorMessage {
                VStack(alignment: .leading, spacing: 8) {
                    Text(localizedError(error))
                        .font(.footnote)
                        .foregroundStyle(palette.danger.color)
                    Button(GoatL10n.sourceText("Retry", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))) {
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
                    Text(GoatL10n.sourceText("Scanning skills on \(model.environmentLabel)…", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .padding(.vertical, 4)
                .listRowBackground(palette.card.color)
            } else if model.filteredSkills.isEmpty {
                if model.errorMessage == nil || !model.allSkills.isEmpty {
                    Text(
                        model.allSkills.isEmpty
                            ? GoatL10n.sourceText("No built-in or global skills found on \(model.environmentLabel). Tap Rescan to check again.", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
                            : GoatL10n.sourceText("No skills match the current filter.", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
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
                Text(GoatL10n.sourceText("Built-in & global skills", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .textCase(nil)
                Spacer()
                Button(model.isLoading ? GoatL10n.sourceText("Scanning…", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) : GoatL10n.sourceText("Rescan", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))) {
                    Task { await model.rescan() }
                }
                .font(.footnote.weight(.medium))
                .foregroundStyle(palette.foreground.color)
                .disabled(model.isLoading)
                .textCase(nil)
            }
        } footer: {
            if !model.globalSkillsDir.isEmpty {
                Text(GoatL10n.sourceText("Global skills directory: \(model.globalSkillsDir)", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
            } else {
                Text(GoatL10n.sourceText("Shows built-in skills and global skills installed on \(model.environmentLabel).", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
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

    private func localizedError(_ error: String) -> String {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        if error == "Skills rescan is unavailable on this client." {
            return GoatL10n.sourceText("Skills rescan is unavailable on this client.", locale: locale)
        }
        if error == "Could not load skills from \(model.environmentLabel)." {
            return GoatL10n.sourceText("Could not load skills from \(model.environmentLabel).", locale: locale)
        }
        return error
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
                        Text(isBuiltIn ? GoatL10n.sourceText("Built-in", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) : GoatL10n.sourceText("Global", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(palette.screen.color, in: Capsule())
                        if !skill.enabled {
                            Text(GoatL10n.sourceText("Off", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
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
        .accessibilityLabel("\(skill.displayName ?? skill.name), \(isBuiltIn ? GoatL10n.sourceText("Built-in", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) : GoatL10n.sourceText("Global", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))), \(skill.enabled ? GoatL10n.sourceText("Enabled", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) : GoatL10n.sourceText("Disabled", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))")
    }
}

private struct SettingsSkillDetailSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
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
                    detailRow("Scope", value: SettingsSkillsModel.isBuiltInScope(skill.scope) ? GoatL10n.sourceText("Built-in", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) : skill.scope.capitalized)
                    detailRow("Status", value: skill.enabled ? GoatL10n.sourceText("Enabled", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) : GoatL10n.sourceText("Disabled", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                    if let plugin = skill.pluginName, !plugin.isEmpty {
                        detailRow("Plugin", value: plugin)
                    }
                } header: {
                    Text(GoatL10n.sourceText("Skill details", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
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
                        Text(GoatL10n.sourceText("Description", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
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
                        Text(GoatL10n.sourceText("Location", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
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
                    Button(GoatL10n.sourceText("Done", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), action: onDismiss)
                }
            }
        }
    }

    private func detailRow(_ title: GoatL10nSourceText, value: String) -> some View {
        HStack {
            Text(GoatL10n.sourceText(title, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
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
