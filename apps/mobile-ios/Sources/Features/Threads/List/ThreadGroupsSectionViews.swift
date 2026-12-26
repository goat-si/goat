import SwiftUI

/// Collapsible Phase 3A manual thread groups section list (`U-P0-13`), adhering to `DESIGN.md`
/// tactile monochrome surfaces and EN/KO localization.
public struct ThreadGroupsSectionListView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let sections: [ResolvedThreadGroupSection]
    let onSelectThread: (ThreadSummary) -> Void
    let onRenameGroup: (ThreadGroupRecord) -> Void
    let onDeleteGroup: (ThreadGroupRecord) -> Void
    let onOpenBoard: (ThreadGroupRecord) -> Void
    let onMoveGroup: (ThreadGroupRecord, ThreadListMoveDirection) -> Void
    /// Folded groups stay folded, as web keeps them (\`sections.ts:55-91\`).
    @AppStorage("goat.threadGroups.collapsedIDs") private var collapsedIDList = ""
    private var collapsedGroupIDs: Set<String> { Set(collapsedIDList.split(separator: ",").map(String.init)) }

    public init(
        sections: [ResolvedThreadGroupSection],
        onSelectThread: @escaping (ThreadSummary) -> Void,
        onRenameGroup: @escaping (ThreadGroupRecord) -> Void,
        onDeleteGroup: @escaping (ThreadGroupRecord) -> Void,
        onOpenBoard: @escaping (ThreadGroupRecord) -> Void,
        onMoveGroup: @escaping (ThreadGroupRecord, ThreadListMoveDirection) -> Void
    ) {
        self.sections = sections
        self.onSelectThread = onSelectThread
        self.onRenameGroup = onRenameGroup
        self.onDeleteGroup = onDeleteGroup
        self.onOpenBoard = onOpenBoard
        self.onMoveGroup = onMoveGroup
    }

    public var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        VStack(alignment: .leading, spacing: 8) {
            // RN's label has no button; New group is in a thread's menu (Web `sectionMenu.ts`).
            Text(GoatL10n.sourceText("Thread groups", locale: effectiveLocale))
                .font(.caption.weight(.medium))
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityAddTraits(.isHeader)
                .padding(.horizontal, 20)
                .padding(.top, 16)

            ForEach(sections) { section in
                let isCollapsed = collapsedGroupIDs.contains(section.id)
                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 8) {
                        Button {
                            collapsedIDList = collapsedGroupIDs.symmetricDifference([section.id]).sorted().joined(separator: ",")
                        } label: {
                            HStack(spacing: 6) {
                                Image(systemName: isCollapsed ? "chevron.right" : "chevron.down")
                                    .font(.caption2.weight(.semibold))
                                    .foregroundStyle(palette.foregroundMuted.color)
                                Text(section.group.displayTitle(locale: effectiveLocale))
                                    .font(.subheadline.weight(.semibold))
                                    .foregroundStyle(palette.foreground.color)
                                    .lineLimit(1)
                                Text("\(section.threads.count)")
                                    .font(.caption.monospacedDigit())
                                    .foregroundStyle(palette.foregroundMuted.color)
                                if section.workingCount > 0 {
                                    Text(GoatL10n.sourceText("\(section.workingCount) working", locale: effectiveLocale))
                                        .font(.caption2.weight(.medium))
                                        .foregroundStyle(palette.foregroundMuted.color)
                                }
                                if section.needsAttentionCount > 0 {
                                    Text(GoatL10n.sourceText("\(section.needsAttentionCount) needs you", locale: effectiveLocale))
                                        .font(.caption2.weight(.semibold))
                                        .foregroundStyle(palette.warning.color)
                                }
                            }
                            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityValue(isCollapsed ? GoatL10n.sourceText("Collapsed", locale: effectiveLocale) : GoatL10n.sourceText("Expanded", locale: effectiveLocale))
                        Menu {
                            Button(GoatL10n.sourceText("Open board", locale: effectiveLocale)) { onOpenBoard(section.group) }
                            Button(GoatL10n.sourceText("Rename group", locale: effectiveLocale)) {
                                onRenameGroup(section.group)
                            }
                            Button(GoatL10n.sourceText("Move up", locale: effectiveLocale)) { onMoveGroup(section.group, .up) }
                                .disabled(ThreadGroupsStore.neighbour(of: section.group, .up, in: sections.map(\.group)) == nil)
                            Button(GoatL10n.sourceText("Move down", locale: effectiveLocale)) { onMoveGroup(section.group, .down) }
                                .disabled(ThreadGroupsStore.neighbour(of: section.group, .down, in: sections.map(\.group)) == nil)
                            Button(GoatL10n.sourceText("Delete group", locale: effectiveLocale), role: .destructive) {
                                onDeleteGroup(section.group)
                            }
                        } label: {
                            Image(systemName: "ellipsis")
                                .font(.caption.weight(.medium))
                                .foregroundStyle(palette.foregroundMuted.color)
                                .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                                .contentShape(Rectangle())
                        }
                        .accessibilityLabel(GoatL10n.sourceText("Group options", locale: effectiveLocale))
                    }
                    .padding(.leading, 16)
                    .padding(.trailing, 4)

                    if !isCollapsed {
                        if section.threads.isEmpty {
                            Text(GoatL10n.sourceText("No threads in this group yet.", locale: effectiveLocale))
                                .font(.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .padding(.horizontal, 28)
                                .padding(.bottom, 12)
                        } else {
                            ForEach(section.threads) { thread in
                                Button {
                                    onSelectThread(thread)
                                } label: {
                                    HStack(spacing: 8) {
                                        Text(GoatThreadTitle.display(thread.title))
                                            .font(.subheadline)
                                            .foregroundStyle(palette.foreground.color)
                                            .lineLimit(1)
                                        Spacer()
                                        if thread.status == .approval || thread.status == .input || thread.status == .request {
                                            Text(GoatL10n.sourceText("Needs you", locale: effectiveLocale))
                                                .font(.caption2.weight(.semibold))
                                                .foregroundStyle(palette.warning.color)
                                        } else if thread.status == .working || thread.runState == .running {
                                            Text(GoatL10n.sourceText("Working", locale: effectiveLocale))
                                                .font(.caption2)
                                                .foregroundStyle(palette.foregroundMuted.color)
                                        }
                                    }
                                    .padding(.horizontal, 28)
                                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                                    .contentShape(Rectangle())
                                }
                                .buttonStyle(.plain)
                            }
                        }
                    }
                }
                .background(palette.card.color)
                .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                .padding(.horizontal, 12)
            }
        }
    }
}
