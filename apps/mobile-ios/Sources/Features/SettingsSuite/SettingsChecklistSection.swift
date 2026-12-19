import SwiftUI

/// "Setup checklist" (RN MobileSetupChecklistSection.tsx:242-383): a header with progress and Show/Hide, then the
/// steps as one grouped card while expanded. ViewThatFits stacks the header when large text leaves no room
/// (RN measures the same case, checklistModel.ts:30-43).
struct SettingsChecklistSection: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var model: SettingsHubViewModel

    var body: some View {
        let checklist = model.checklist
        Section {
            if !model.isChecklistCollapsed {
                ForEach(checklist.items) { item in
                    Group {
                        // A step whose destination is not registered stays readable but is not a button.
                        if model.canOpen(item.request) {
                            Button { model.open(item.request) } label: { stepRow(item, opens: true) }
                                .buttonStyle(.plain)
                        } else {
                            stepRow(item, opens: false)
                        }
                    }
                        .listRowBackground(palette.groupedCard.color)
                        .accessibilityLabel("\(item.title), \(item.statusLabel)")
                        .accessibilityHint(item.description)
                }
            }
        } header: {
            ViewThatFits(in: .horizontal) {
                HStack(alignment: .center, spacing: 8) {
                    titleBlock(checklist)
                    Spacer(minLength: 8)
                    toggleButton
                }
                VStack(alignment: .leading, spacing: 8) {
                    titleBlock(checklist)
                    toggleButton
                }
            }
            .textCase(nil)
        }
    }

    private func titleBlock(_ checklist: SettingsChecklist) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text("Setup checklist")
                .font(.footnote.weight(.medium))
                .foregroundStyle(palette.foregroundMuted.color)
            Text(checklist.progressText)
                .font(.caption)
                .monospacedDigit()
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .fixedSize(horizontal: true, vertical: false)
    }

    private var toggleButton: some View {
        Button(model.isChecklistCollapsed ? "Show checklist" : "Hide checklist") {
            model.toggleChecklist()
        }
        .font(.caption.weight(.medium))
        .buttonStyle(.bordered)
        .buttonBorderShape(.roundedRectangle(radius: 12))
        .tint(palette.foreground.color)
        .accessibilityValue(model.isChecklistCollapsed ? "Collapsed" : "Expanded")
    }

    private func stepRow(_ item: SettingsChecklistItem, opens: Bool) -> some View {
        HStack(spacing: 12) {
            Image(systemName: item.symbol)
                .font(.body)
                .foregroundStyle(symbolColor(item.status))
                .frame(width: 22)
            VStack(alignment: .leading, spacing: 2) {
                Text(item.title)
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                Text(item.description)
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 8)
            Text(item.statusLabel)
                .font(item.status == .attention ? .caption.weight(.medium) : .caption)
                .foregroundStyle(item.status == .attention ? palette.danger.color : palette.foregroundMuted.color)
                .lineLimit(1)
                .fixedSize(horizontal: true, vertical: false)
            if opens {
                Image(systemName: "chevron.right")
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(palette.iconMuted.color)
            }
        }
        .padding(.vertical, 2)
        .contentShape(Rectangle())
    }

    private func symbolColor(_ status: SettingsChecklistStatus) -> Color {
        switch status {
        case .attention: palette.danger.color
        case .done: palette.foreground.color
        case .skipped, .pending: palette.iconMuted.color
        }
    }
}
