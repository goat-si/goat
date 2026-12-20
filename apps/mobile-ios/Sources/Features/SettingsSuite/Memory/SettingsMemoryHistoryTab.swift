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

        if model.historyDayGroups.isEmpty {
            Section("Recent changes") {
                Text("No history runs recorded yet.")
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
        }
    }

    private func runRow(_ run: SettingsMemoryV2HistoryRun) -> some View {
        let isExpanded = model.isRunExpanded(run.runID)
        let isReverted = model.isRunReverted(run)
        let fileCountLabel = run.files.count == 1 ? "1 file" : "\(run.files.count) files"
        let meta = "\(SettingsMemoryV2Helpers.historyKindLabel(for: run.kind)) · \(SettingsMemoryV2Helpers.formatDateLabel(run.at)) · \(run.deviceLabel) · \(fileCountLabel)"

        return VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(run.summary)
                    .font(.body.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                Spacer(minLength: 8)
                if isReverted {
                    Text("Reverted")
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
            Text(meta)
                .font(.footnote)
                .monospacedDigit()
                .foregroundStyle(palette.foregroundMuted.color)

            HStack(spacing: 8) {
                filterChip(title: isExpanded ? "Hide diff" : "View diff", selected: isExpanded) {
                    model.toggleExpandedRun(run.runID)
                }
                if model.actions.onRevertRun != nil, run.revertible, !isReverted {
                    if model.confirmRevertRunID == run.runID {
                        filterChip(title: "Confirm revert", selected: true) {
                            Task { await model.confirmRevert(run) }
                        }
                        filterChip(title: "Cancel", selected: false) {
                            model.confirmRevertRunID = nil
                        }
                    } else {
                        filterChip(title: "Revert", selected: false) {
                            model.confirmRevertRunID = run.runID
                        }
                    }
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
                                        ? "Hide metadata"
                                        : "Hiding \(parsed.hiddenMetaCount) timestamp metadata lines · Show metadata")
                                        .font(.footnote)
                                        .monospacedDigit()
                                        .foregroundStyle(palette.foregroundMuted.color)
                                }
                                .buttonStyle(.settingsRowAction)
                            }
                            ForEach(Array(parsed.lines.enumerated()), id: \.offset) { _, line in
                                let prefix = line.kind == .add ? "+" : (line.kind == .remove ? "-" : " ")
                                let a11y = line.kind == .add
                                    ? "Added line: \(line.text)"
                                    : (line.kind == .remove ? "Removed line: \(line.text)" : line.text)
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
