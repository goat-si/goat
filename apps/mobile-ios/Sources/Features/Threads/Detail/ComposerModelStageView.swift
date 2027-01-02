import SwiftUI

/// Stage 2: the same sheet expanded upward. Provider dock, one raised hero card with its own search line and the
/// models, and the effort deck plus dropdowns pinned in the thumb zone (RN `ThreadSettingsModelStage`).
struct ComposerModelStageView: View {
    @FocusState private var searchFocused: Bool
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.composerFavoritesSync) private var stars
    @Binding var state: ComposerPickerState
    /// Nil on the catalog-only route (RN ThreadModelPicker): no way back to the effort stage.
    let onCollapse: (() -> Void)?
    let onClose: () -> Void
    @State private var previewIndex: Int?

    private var deckTitle: String {
        if let previewIndex, state.displayedSliderSteps.indices.contains(previewIndex) {
            return ComposerPickerL10n.hostLabel(state.displayedSliderSteps[previewIndex].label)
        }
        return state.effortTitle
    }

    private var copyLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        VStack(spacing: 0) {
            topBar
            providerDock
            heroCard
                .padding(.horizontal, 12)
                .padding(.bottom, 8)
            deck
            ComposerPickerFooter(state: $state)
                .padding(.bottom, 4)
        }
    }

    private var topBar: some View {
        HStack(spacing: 0) {
            if let onCollapse {
                iconButton("chevron.down", label: ComposerPickerL10n.backToReasoning(copyLocale), action: onCollapse)
            } else {
                iconButton("xmark", label: ComposerPickerL10n.close(copyLocale), action: onClose)
            }
            Text(ComposerPickerL10n.title(copyLocale))
                .font(.system(size: 16, weight: .semibold))
                .foregroundStyle(palette.foreground.color)
                .frame(maxWidth: .infinity)
                .accessibilityAddTraits(.isHeader)
            if onCollapse != nil {
                iconButton("xmark", label: ComposerPickerL10n.close(copyLocale), action: onClose)
            } else {
                Color.clear.frame(width: ComposerPickerLayout.cornerSlot, height: ComposerPickerLayout.cornerSlot)
            }
        }
        .padding(.horizontal, 8)
        .padding(.top, 14)
        .padding(.bottom, 2)
    }

    private func iconButton(_ symbol: String, label: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(palette.icon.color)
                .frame(width: ComposerPickerLayout.cornerSlot, height: ComposerPickerLayout.cornerSlot)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }

    private var providerDock: some View {
        ScrollViewReader { proxy in
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 4) {
                    // A tab keeps its identity while its account changes.
                    ForEach(state.dockTabs.map { (id: state.dockID(of: $0), tab: $0) }, id: \.id) { entry in
                        dockTab(entry.tab).id(entry.id)
                    }
                }
                .padding(.horizontal, 12)
                .padding(.bottom, 8)
            }
            .scrollBounceBehavior(.basedOnSize, axes: .horizontal)
            .onAppear { proxy.scrollTo(state.dockID(of: state.activeTab)) }
            .onChange(of: state.dockID(of: state.activeTab)) { _, id in withAnimation(.snappy(duration: 0.22)) { proxy.scrollTo(id) } }
        }
    }

    private func dockTab(_ tab: ComposerProviderTab) -> some View {
        let active = tab == state.activeTab
        return Button {
            state.selectTab(tab)
        } label: {
            HStack(spacing: 6) {
                switch tab {
                case .favorites:
                    Image(systemName: active ? "star.fill" : "star")
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(active ? palette.icon.color : palette.iconMuted.color)
                case .provider(let key):
                    ComposerProviderMark(account: state.account(for: tab), size: 14, surface: active ? palette.card.color : nil)
                    Text(state.account(for: tab)?.dockName ?? key)
                        .font(.system(size: 14, weight: active ? .semibold : .medium))
                        .foregroundStyle(active ? palette.foreground.color : palette.foregroundMuted.color)
                }
            }
            .padding(.horizontal, 12)
            .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
            .background(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .fill(active ? palette.card.color : Color.clear)
                    .shadow(color: Color.black.opacity(active ? 0.08 : 0), radius: 4, x: 0, y: 1)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .strokeBorder(active ? palette.border.color : Color.clear, lineWidth: GoatTokens.Layout.hairlineWidth)
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(tabLabel(tab))
        .accessibilityAddTraits(active ? [.isSelected, .isButton] : .isButton)
    }

    private func tabLabel(_ tab: ComposerProviderTab) -> String {
        switch tab {
        case .favorites: return ComposerPickerL10n.favorites(copyLocale)
        case .provider(let key):
            guard let account = state.account(for: tab) else { return key }
            return state.namesAccount(account) ? account.fullLabel : account.name
        }
    }

    private func isFavorite(_ model: ComposerModelOption) -> Bool { stars?.isFavorite(model) ?? state.isFavorite(model) }

    /// The favorites tab lists starred models only, also when two providers share a model id.
    private var rows: [ComposerModelOption] {
        guard state.activeTab == .favorites, state.searchQuery.trimmingCharacters(in: .whitespaces).isEmpty else { return state.visibleModels }
        return state.visibleModels.filter(isFavorite)
    }

    /// Scroll target when switching the active `providerSources` pill: selected model when present in the new source, else top row.
    nonisolated static func sourceChangeScrollTarget(
        rows: [ComposerModelOption],
        selectedKey: String? = nil
    ) -> (id: String, anchor: UnitPoint)? {
        if let selectedKey, rows.contains(where: { $0.selectionKey == selectedKey }) {
            return (selectedKey, .center)
        }
        return rows.first.map { ($0.selectionKey, .top) }
    }

    private var heroCard: some View {
        VStack(spacing: 0) {
            if let account = state.headerAccount {
                ComposerAccountMenu(account: account, siblings: state.siblings(of: account)) { state.switchAccount(to: $0) }
            }
            if state.searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
               let activeSource = state.activeProviderSource,
               !state.activeProviderSources.isEmpty {
                ComposerProviderSourceMenu(
                    providerName: state.account(for: state.activeTab)?.name ?? "",
                    active: activeSource,
                    sources: state.activeProviderSources
                ) { source in
                    state.selectProviderSource(source)
                }
            }
            searchLine
            if rows.isEmpty {
                Text(state.emptyStateText(locale: copyLocale))
                    .font(.system(size: 14))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .padding(.vertical, 40)
            } else {
                ScrollViewReader { proxy in
                    ScrollView {
                        LazyVStack(spacing: 0) {
                            ForEach(rows, id: \.selectionKey) { model in
                                modelRow(model).id(model.selectionKey)
                            }
                        }
                        .padding(6)
                    }
                    .scrollDismissesKeyboard(.interactively)
                    .onAppear {
                        if let key = state.selectedModel?.selectionKey {
                            proxy.scrollTo(key, anchor: .center)
                        }
                    }
                    .onChange(of: state.activeProviderSource?.id) { _, newSourceID in
                        guard newSourceID != nil,
                              state.searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                              let target = Self.sourceChangeScrollTarget(rows: rows, selectedKey: state.selectedModel?.selectionKey)
                        else { return }
                        proxy.scrollTo(target.id, anchor: target.anchor)
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: ComposerPickerLayout.heroCardRadius, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: ComposerPickerLayout.heroCardRadius, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
        )
        .shadow(color: Color.black.opacity(0.06), radius: 10, x: 0, y: 4)
    }

    private var searchLine: some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: 15, weight: .medium))
                .foregroundStyle(palette.iconMuted.color)
            TextField(state.searchPlaceholder(locale: copyLocale), text: $state.searchQuery)
                .font(.system(size: 16))
                .foregroundStyle(palette.foreground.color)
                .autocorrectionDisabled()
                #if os(iOS)
                .textInputAutocapitalization(.never)
                #endif
                .submitLabel(.search)
                .focused($searchFocused)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            GoatSearchClearButton(text: $state.searchQuery, focus: $searchFocused)
            modelFilterMenu
        }
        .padding(.leading, 14)
        .padding(.trailing, 4)
        .overlay(alignment: .bottom) {
            Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth)
        }
    }

    /// RN `ThreadSettingsModelStage.tsx:287-307`: trailing "Model filters" menu with "Show legacy models" and
    /// "Manage hidden models" toggles.
    private var modelFilterMenu: some View {
        Menu {
            Section(ComposerPickerL10n.modelFilters(copyLocale)) {
                if state.hasLegacyModels {
                    Toggle(ComposerPickerL10n.showLegacy(copyLocale), isOn: $state.showLegacy)
                }
                Toggle(ComposerPickerL10n.manageHidden(copyLocale), isOn: $state.manageHidden)
            }
        } label: {
            Image(
                systemName: state.hasActiveModelFilter
                    ? "line.3.horizontal.decrease.circle.fill"
                    : "line.3.horizontal.decrease"
            )
            .font(.system(size: 16, weight: .medium))
            .foregroundStyle(state.hasActiveModelFilter ? palette.icon.color : palette.iconMuted.color)
            .goatMinTouchTarget()
        }
        .menuOrder(.fixed)
        .accessibilityLabel(ComposerPickerL10n.filterModels(copyLocale))
        .accessibilityAddTraits(state.hasActiveModelFilter ? .isSelected : [])
    }

    private func modelRow(_ model: ComposerModelOption) -> some View {
        let selected = state.isSelected(model)
        let favorite = isFavorite(model)
        let hidden = state.isHidden(model)
        let unavailable = model.isUnavailable || state.isSourceUnavailable(model)
        let inert = state.isInert(model)
        let account = state.rowAccount(for: model)
        return HStack(spacing: 0) {
            Button {
                state.selectModel(id: model.id, providerInstanceID: model.providerInstanceID)
            } label: {
                HStack(spacing: 8) {
                    if state.activeTab == .favorites {
                        ComposerProviderMark(
                            account: ComposerProviderAccount(model: model), size: 15,
                            surface: selected ? palette.rowSelected.color : palette.card.color
                        )
                    }
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 8) {
                            Text(model.displayName)
                                .font(.system(size: 15, weight: selected ? .semibold : .medium))
                                .foregroundStyle(inert ? palette.foregroundMuted.color : palette.foreground.color)
                                .lineLimit(1)
                                .truncationMode(.middle)
                            if let account { ComposerAccountPill(account: account, onSelectedRow: selected) }
                            if state.isDefaultModel(model) {
                                Text(ComposerPickerL10n.defaultTag(copyLocale))
                                    .font(.system(size: 12))
                                    .foregroundStyle(selected ? palette.foregroundMuted.color : palette.iconMuted.color)
                            }
                            if model.isLegacy {
                                Text(ComposerPickerL10n.legacyTag(copyLocale))
                                    .font(.system(size: 12))
                                    .foregroundStyle(palette.iconMuted.color)
                            }
                            if hidden {
                                Text(ComposerPickerL10n.hiddenTag(copyLocale))
                                    .font(.system(size: 12))
                                    .foregroundStyle(palette.iconMuted.color)
                            }
                            if unavailable {
                                Text(ComposerPickerL10n.unavailableTag(copyLocale))
                                    .font(.system(size: 12))
                                    .foregroundStyle(palette.foregroundMuted.color)
                            }
                        }
                        if let subtitle = model.subtitle, !subtitle.isEmpty {
                            Text(subtitle)
                                .font(.system(size: 12))
                                .foregroundStyle(palette.foregroundMuted.color)
                                .lineLimit(1)
                        }
                        if model.capabilities.hasVisibleMetadata {
                            capabilityStrip(model.capabilities, selected: selected)
                        }
                    }
                    .padding(.vertical, 4)
                    Spacer(minLength: 0)
                }
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(inert)
            .accessibilityLabel(
                [
                    model.displayName,
                    model.subtitle,
                    capabilityAccessibilitySummary(model.capabilities),
                    account?.fullLabel ?? model.providerLabel,
                    state.isDefaultModel(model) ? ComposerPickerL10n.defaultTag(copyLocale) : nil,
                    model.isLegacy ? ComposerPickerL10n.legacyTag(copyLocale) : nil,
                    hidden ? ComposerPickerL10n.hiddenTag(copyLocale) : nil,
                    unavailable ? ComposerPickerL10n.unavailableTag(copyLocale) : nil,
                ]
                .compactMap { $0 }
                .joined(separator: ", ")
            )
            .accessibilityAddTraits(selected ? .isSelected : [])
            if state.manageHidden && model.canHide {
                Button {
                    state.toggleHidden(modelID: model.id)
                } label: {
                    Image(systemName: hidden ? "eye.slash" : "eye")
                        .font(.system(size: 16, weight: .medium))
                        .foregroundStyle(hidden ? palette.iconMuted.color : palette.icon.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel(ComposerPickerL10n.toggleHidden("\(model.providerLabel), \(model.displayName)", isHidden: hidden, copyLocale))
            }
            Button {
                if stars?.toggle(model, isStarred: favorite) == nil { state.toggleFavorite(modelID: model.id) }
            } label: {
                Image(systemName: favorite ? "star.fill" : "star")
                    .font(.system(size: 15, weight: .medium))
                    .foregroundStyle(favorite ? palette.icon.color : palette.iconMuted.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel(ComposerPickerL10n.toggleFavorite("\(model.providerLabel), \(model.displayName)", isFavorite: favorite, copyLocale))
        }
        .padding(.leading, 12)
        .background(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .fill(selected ? palette.rowSelected.color : Color.clear)
        )
    }

    @ViewBuilder
    private func capabilityStrip(_ caps: ComposerModelCapabilities, selected: Bool) -> some View {
        let items = capabilityTokens(caps)
        let lifecycle = capabilityLifecycleLabel(caps)
        if !items.isEmpty || lifecycle != nil {
            HStack(spacing: 6) {
                if let lifecycle {
                    Text(lifecycle)
                        .font(.system(size: 12, weight: GoatL10n.fontWeight(for: .medium, locale: copyLocale)))
                        .foregroundStyle(caps.isRetiring ? palette.attention.color : (selected ? palette.foregroundMuted.color : palette.iconMuted.color))
                        .lineLimit(1)
                }
                if !items.isEmpty {
                    Text(items.joined(separator: " \u{00B7} "))
                        .font(.system(size: 12).monospacedDigit())
                        .foregroundStyle(selected ? palette.foregroundMuted.color : palette.iconMuted.color)
                        .lineLimit(1)
                        .truncationMode(.tail)
                }
            }
        }
    }

    private func capabilityTokens(_ caps: ComposerModelCapabilities) -> [String] {
        var tokens: [String] = []
        if let ctx = caps.contextLabel { tokens.append(ctx) }
        if let out = caps.maxOutputLabel { tokens.append(ComposerPickerL10n.capMaxOutput(out, copyLocale)) }
        if caps.hasImage { tokens.append(ComposerPickerL10n.capImage(copyLocale)) }
        if caps.hasVideo { tokens.append(ComposerPickerL10n.capVideo(copyLocale)) }
        if caps.hasAudio { tokens.append(ComposerPickerL10n.capAudio(copyLocale)) }
        if caps.hasPdf { tokens.append(ComposerPickerL10n.capPdf(copyLocale)) }
        if caps.hasReasoning { tokens.append(ComposerPickerL10n.capReasoning(copyLocale)) }
        if caps.hasFast { tokens.append(ComposerPickerL10n.capFast(copyLocale)) }
        if caps.hasWebSearch { tokens.append(ComposerPickerL10n.capWebSearch(copyLocale)) }
        if caps.hasMultiAgent { tokens.append(ComposerPickerL10n.capMultiAgent(copyLocale)) }
        return tokens
    }

    private func capabilityLifecycleLabel(_ caps: ComposerModelCapabilities) -> String? {
        if caps.isRetiring {
            if let target = caps.upgradeTargetSlug {
                return ComposerPickerL10n.capRetiringUpgrade(target, copyLocale)
            }
            return ComposerPickerL10n.capRetiring(copyLocale)
        }
        if let target = caps.upgradeTargetSlug {
            return ComposerPickerL10n.capUpgrade(target, copyLocale)
        }
        return nil
    }

    private func capabilityAccessibilitySummary(_ caps: ComposerModelCapabilities) -> String? {
        let parts = [capabilityLifecycleLabel(caps)].compactMap { $0 } + capabilityTokens(caps)
        return parts.isEmpty ? nil : parts.joined(separator: ", ")
    }

    private var deck: some View {
        VStack(spacing: 4) {
            HStack(spacing: 12) {
                Text(ComposerPickerL10n.hostLabel(state.selectedModel?.displayName ?? state.config.modelLabel))
                    .font(.system(size: 12))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
                Spacer(minLength: 0)
                Text(deckTitle)
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.foreground.color)
            }
            ComposerEffortSliderRow(state: $state, showsLabels: false) { previewIndex = $0 }
        }
        .padding(.horizontal, 16)
        .padding(.top, 10)
        .padding(.bottom, 4)
        .overlay(alignment: .top) {
            Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth)
        }
    }
}
