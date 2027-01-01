import SwiftUI

/// History tab of MemoryV2Screen (apps/mobile/src/features/settings/MemoryV2Screen.tsx:1189-1270).
struct SettingsMemoryHistoryTab: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var model: SettingsMemoryV2ViewModel

    var body: some View {
        Section {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(SettingsMemoryV2HistoryFilter.allCases) { item in
                        filterChip(title: item.label, selected: model.historyFilter == item) {
                            model.historyFilter = item
                        }
                    }
                }
                .padding(.vertical, 2)
            }
            .listRowBackground(palette.groupedCard.color)
        }

        if model.snapshot == nil {
            ProgressView().listRowBackground(palette.groupedCard.color)
        } else if model.historyDayGroups.isEmpty {
            Section(GoatL10n.sourceText("Recent changes")) {
                // A filter that hides every change does not mean that there are none.
                Text(model.historyFilter == .all ? GoatL10n.sourceText("No history runs recorded yet.") : GoatL10n.sourceText("No results"))
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .listRowBackground(palette.groupedCard.color)
            }
        } else {
            ForEach(model.historyDayGroups) { dayGroup in
                Section(dayGroup.dayLabel) {
                    ForEach(dayGroup.runs) { run in
                        runRow(run)
                    }
                }
            }
            // The computer refuses `memory_revert_run` from a phone (phone_policy.rs, MemoryRevertRun).
            if model.historyDayGroups.contains(where: { $0.runs.contains { $0.revertible && !model.isRunReverted($0) } }) {
                Section {
                } footer: {
                    Text(SettingsL10n.pair(
                        en: "To revert a change, open Memory in GOAT on your computer.",
                        ko: "변경을 되돌리려면 컴퓨터의 GOAT에서 메모리를 여세요."
                    ))
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                }
            }
        }
    }

    private func runRow(_ run: SettingsMemoryV2HistoryRun) -> some View {
        let isExpanded = model.isRunExpanded(run.runID)
        let isReverted = model.isRunReverted(run)
        let fileCountLabel = run.files.count == 1 ? GoatL10n.sourceText("1 file") : GoatL10n.sourceText("\(run.files.count) files")
        let meta = "\(SettingsMemoryV2Helpers.historyKindLabel(for: run.kind)) · \(SettingsMemoryV2Helpers.formatDateLabel(run.at)) · \(run.deviceLabel) · \(fileCountLabel)"

        return VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(run.summary)
                    .font(.body.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                Spacer(minLength: 8)
                if isReverted {
                    Text(GoatL10n.sourceText("Reverted"))
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
            Text(meta)
                .font(.footnote)
                .monospacedDigit()
                .foregroundStyle(palette.foregroundMuted.color)

            HStack(spacing: 8) {
                filterChip(title: isExpanded ? GoatL10n.sourceText("Hide diff") : GoatL10n.sourceText("View diff"), selected: isExpanded) {
                    model.toggleExpandedRun(run.runID)
                }
            }

            if isExpanded {
                VStack(alignment: .leading, spacing: 8) {
                    ForEach(run.files) { fileDiff in
                        let parsed = SettingsMemoryV2Helpers.parseAccessibleDiffLines(fileDiff.unifiedDiff, showMeta: model.showDiffMeta)
                        VStack(alignment: .leading, spacing: 4) {
                            Text(fileDiff.path)
                                .font(.footnote.weight(.semibold))
                                .foregroundStyle(palette.foreground.color)
                            if parsed.hiddenMetaCount > 0 || model.showDiffMeta {
                                Button {
                                    model.showDiffMeta.toggle()
                                } label: {
                                    Text(model.showDiffMeta
                                        ? GoatL10n.sourceText("Hide metadata")
                                        : GoatL10n.sourceText("Hiding \(parsed.hiddenMetaCount.formatted()) timestamp metadata lines · Show metadata"))
                                        .font(.footnote)
                                        .monospacedDigit()
                                        .foregroundStyle(palette.foregroundMuted.color)
                                }
                                .buttonStyle(.settingsRowAction)
                            }
                            ForEach(Array(parsed.lines.enumerated()), id: \.offset) { _, line in
                                let prefix = line.kind == .add ? "+" : (line.kind == .remove ? "-" : " ")
                                let a11y = line.kind == .add
                                    ? GoatL10n.sourceText("Added line: \(line.text)")
                                    : (line.kind == .remove ? GoatL10n.sourceText("Removed line: \(line.text)") : line.text)
                                Text("\(prefix) \(line.text)")
                                    .font(.footnote)
                                    .foregroundStyle(lineColor(line.kind))
                                    .accessibilityLabel(a11y)
                            }
                        }
                    }
                }
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(palette.screen.color)
                .clipShape(RoundedRectangle(cornerRadius: 12))
                .overlay(RoundedRectangle(cornerRadius: 12).stroke(palette.border.color, lineWidth: 1))
            }
        }
        .listRowBackground(palette.groupedCard.color)
    }

    private func lineColor(_ kind: SettingsMemoryAccessibleDiffLine.Kind) -> Color {
        switch kind {
        case .add: return palette.foreground.color
        case .remove: return palette.danger.color
        case .context: return palette.foregroundMuted.color
        }
    }

    private func filterChip(title: String, selected: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title)
                .font(.footnote.weight(.medium))
                .foregroundStyle(selected ? palette.primaryForeground.color : palette.foreground.color)
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
                .frame(minWidth: 44)
                .background(selected ? palette.primary.color : palette.groupedCard.color)
                .clipShape(Capsule())
                .overlay(Capsule().stroke(selected ? palette.primary.color : palette.border.color, lineWidth: 1))
        }
        .buttonStyle(.settingsRowAction)
        .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
    }
}
