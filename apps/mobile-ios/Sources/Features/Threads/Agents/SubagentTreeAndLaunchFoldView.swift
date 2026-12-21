import SwiftUI

public struct AgentStatusDot: View {
    var tone: AgentRowTone
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var colorScheme

    public init(tone: AgentRowTone) { self.tone = tone }

    public var body: some View {
        Circle().fill(agentToneColor(tone, palette: palette, scheme: colorScheme))
        .frame(width: 8, height: 8)
        .accessibilityHidden(true)
    }
}

/// RN's model label falls back to "Not reported" (`subagentDisplay.ts:79-83`), so the metadata line beside the
/// provider icon is never empty (`SubagentRow.tsx:213-225`).
func agentMetadataLabel(_ metadata: String?) -> String? {
    let trimmed = metadata?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
    return trimmed.isEmpty ? "Not reported" : trimmed
}

/// RN SubagentStatusDot.tsx:6-18: adaptive-sky, -emerald and -rose (Tailwind 600 in Light, 400 in Dark), fixed
/// across themes; stopped (nil) uses the muted foreground.
func agentToneHex(_ tone: AgentRowTone, dark: Bool) -> GoatHexColor? {
    switch tone {
    case .working: GoatHexColor(hex: dark ? 0x38BDF8 : 0x0284C7)
    case .completed: GoatHexColor(hex: dark ? 0x34D399 : 0x059669)
    case .failed: GoatHexColor(hex: dark ? 0xFB7185 : 0xE11D48)
    case .stopped: nil
    }
}

private func agentToneColor(_ tone: AgentRowTone, palette: GoatColorPalette, scheme: ColorScheme) -> Color {
    agentToneHex(tone, dark: scheme == .dark)?.color ?? palette.foregroundMuted.color
}

public struct SubagentRowStop {
    public var confirmation: AgentStopConfirmation
    /// The stop request is in flight: RN disables the control and announces "Stopping" (SubagentStopButton.tsx:30-57).
    public var stopping: Bool
    public var perform: () -> Void

    public init(confirmation: AgentStopConfirmation, stopping: Bool = false, perform: @escaping () -> Void) {
        self.confirmation = confirmation
        self.stopping = stopping
        self.perform = perform
    }
}

public struct SubagentRowView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var colorScheme
    private let row: AgentRowModel
    private let elapsed: String?
    private let metadata: String?
    private let openHint: String
    private let onOpen: (() -> Void)?
    private let stop: SubagentRowStop?
    private let workflowExpanded: Bool?
    private let details: ThreadAgentRowDetails?
    private let providerDriver: String?
    @State private var confirming = false

    public init(
        row: AgentRowModel,
        elapsed: String?,
        metadata: String?,
        openHint: String,
        onOpen: (() -> Void)?,
        stop: SubagentRowStop?,
        workflowExpanded: Bool? = nil,
        details: ThreadAgentRowDetails? = nil,
        providerDriver: String? = nil
    ) {
        self.row = row
        self.elapsed = elapsed
        self.metadata = metadata
        self.openHint = openHint
        self.onOpen = onOpen
        self.stop = stop
        self.workflowExpanded = workflowExpanded
        self.details = details
        self.providerDriver = providerDriver
    }

    public var body: some View {
        HStack(alignment: .center, spacing: 0) {
            rowBody
            if let stop {
                Button {
                    confirming = true
                } label: {
                    Image(systemName: "stop.fill")
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(palette.danger.color)
                        .frame(width: 44, height: 44)
                }
                .buttonStyle(.plain)
                .disabled(stop.stopping)
                .accessibilityLabel(stop.confirmation.accessibilityLabel(stopping: stop.stopping))
                .alert(stop.confirmation.title, isPresented: $confirming) {
                    Button(stop.confirmation.confirmLabel, role: .destructive) { stop.perform() }
                    Button("Cancel", role: .cancel) {}
                } message: {
                    Text(stop.confirmation.message)
                }
            }
        }
    }

    @ViewBuilder
    private var rowBody: some View {
        let body = rowContent.accessibilityHint(openHint)
        if let onOpen {
            Button(action: onOpen) { body }
                .buttonStyle(.plain)
        } else {
            body
        }
    }

    private var rowContent: some View {
        // RN SubagentRow.tsx:76-80: the dot sits in its own 20pt-high column, 12pt from the text column.
        HStack(alignment: .top, spacing: 12) {
            AgentStatusDot(tone: row.tone)
                .frame(height: 20)
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 8) {
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Text(row.title)
                            .agentText(size: 15, weight: .semibold, relativeTo: .subheadline)
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(1)
                        Text("·")
                            .agentText(size: 13, relativeTo: .caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .accessibilityHidden(true)
                        Text(row.statusLabel)
                            .agentText(size: 13, weight: .medium, relativeTo: .caption)
                            .foregroundStyle(agentToneColor(row.tone, palette: palette, scheme: colorScheme))
                            .lineLimit(1)
                            .layoutPriority(1)
                    }
                    Spacer(minLength: 0)
                    if let elapsed {
                        Text(elapsed)
                            .agentText(size: 13, relativeTo: .caption, digits: true)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                            .layoutPriority(1)
                    }
                    if onOpen != nil {
                        Image(systemName: workflowExpanded.map { $0 ? "chevron.up" : "chevron.down" } ?? "chevron.right")
                            .font(.system(size: 12, weight: .semibold))
                            .foregroundStyle(palette.iconMuted.color)
                    }
                }
                .frame(minHeight: 20)
                HStack(spacing: 6) {
                    ThreadChildKindBadge(kind: row.childKind)
                    if row.isReadOnlyNative {
                        ThreadReadOnlyNativeBadge()
                    }
                    Spacer(minLength: 0)
                }
                HStack(spacing: 6) {
                    if let driver = details?.providerDriver ?? providerDriver {
                        GoatProviderGlyph(provider: driver, size: 13)
                    } else {
                        Image(systemName: row.childKind.systemImage).font(.system(size: 12))
                    }
                    if let label = agentMetadataLabel(metadata) {
                        Text(label).agentText(size: 13, relativeTo: .caption).lineLimit(1)
                    }
                    if let branch = details?.branch, !branch.isEmpty {
                        workspaceItem("Branch", value: branch, symbol: "arrow.triangle.branch")
                    }
                    if let folder = details?.folder, !folder.isEmpty {
                        workspaceItem("Folder", value: folder, symbol: "folder")
                    }
                }
                .foregroundStyle(palette.foregroundMuted.color)
                if let memory = details?.memoryLabel {
                    Text(memory).agentText(size: 13, relativeTo: .caption).foregroundStyle(palette.foregroundMuted.color)
                }
                if let detail = row.detail, !detail.isEmpty {
                    Text(detail)
                        .agentText(size: 13, relativeTo: .caption)
                        // RN colors a failed agent's detail with the failed tone's adaptive rose (SubagentRow.tsx:118-126).
                        .foregroundStyle(row.tone == .failed
                            ? agentToneColor(.failed, palette: palette, scheme: colorScheme)
                            : palette.foregroundMuted.color)
                        .lineLimit(3)
                        .multilineTextAlignment(.leading)
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.vertical, 14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .contentShape(Rectangle())
    }

    private func workspaceItem(_ label: String, value: String, symbol: String) -> some View {
        HStack(spacing: 6) {
            Text("·").accessibilityHidden(true)
            Image(systemName: symbol)
            Text(value).lineLimit(1)
        }.agentText(size: 12, relativeTo: .caption).accessibilityElement(children: .ignore).accessibilityLabel("\(label): \(value)")
    }
}


public struct ThreadAgentsSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    private let rows: [AgentSheetRow]
    private let detailsByIndex: [Int: ThreadAgentRowDetails]
    private let providerDriverByIndex: [Int: String]
    private let onClose: () -> Void
    private let onOpen: (AgentOpenTarget) -> Void
    private let onStop: (AgentStopTarget) -> Void
    private let stoppingAgentIDs: Set<String>

    public init(
        rows: [AgentSheetRow],
        detailsByIndex: [Int: ThreadAgentRowDetails] = [:],
        providerDriverByIndex: [Int: String] = [:],
        stoppingAgentIDs: Set<String> = [],
        onClose: @escaping () -> Void,
        onOpen: @escaping (AgentOpenTarget) -> Void = { _ in },
        onStop: @escaping (AgentStopTarget) -> Void = { _ in }
    ) {
        self.rows = rows
        self.detailsByIndex = detailsByIndex
        self.providerDriverByIndex = providerDriverByIndex
        self.stoppingAgentIDs = stoppingAgentIDs
        self.onClose = onClose
        self.onOpen = onOpen
        self.onStop = onStop
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public var body: some View {
        let isKo = GoatL10n.isKoreanLocale(effectiveLocale)
        let title = ThreadAgentsGrouping.sheetTitle(for: rows, locale: effectiveLocale)
        let sections = ThreadAgentsGrouping.indexedRowSections(for: rows, locale: effectiveLocale)
        VStack(alignment: .leading, spacing: 0) {
            ZStack {
                Text(title)
                    .agentText(size: 18, weight: .semibold, relativeTo: .title3)
                    .foregroundStyle(palette.foreground.color)
                    .accessibilityAddTraits(.isHeader)
                HStack {
                    Spacer(minLength: 0)
                    Button(action: onClose) {
                        Image(systemName: "xmark")
                            .font(.system(size: 15, weight: .medium))
                            .foregroundStyle(palette.icon.color)
                            .frame(width: 36, height: 36)
                            .background(palette.card.color, in: Circle())
                            .overlay(Circle().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth))
                            .shadow(color: Color.black.opacity(0.08), radius: 4, x: 0, y: 1)
                            .frame(width: 44, height: 44)
                            .contentShape(Circle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(isKo ? "닫기" : "Close agents")
                }
            }
            .padding(.horizontal, 16)
            .padding(.top, 12)
            .padding(.bottom, 4)
            if rows.isEmpty {
                Text(isKo ? "이 턴에 실행된 에이전트가 없습니다." : "No agents in this turn.")
                    .agentText(size: 14, relativeTo: .subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(maxWidth: .infinity, alignment: .center)
                    .padding(.horizontal, 20)
                    .padding(.top, 24)
            } else {
                agentSheetList {
                    VStack(alignment: .leading, spacing: 0) {
                        ForEach(sections) { section in
                            ThreadAgentsSectionHeaderView(kind: section.kind, title: section.title)
                            ForEach(section.items, id: \.index) { entry in
                                SubagentRowView(
                                    row: entry.row.model,
                                    elapsed: entry.row.elapsedLabel,
                                    metadata: entry.row.metadata,
                                    openHint: entry.row.openHint,
                                    onOpen: entry.row.openTarget.map { target in { onOpen(target) } },
                                    stop: zip2(entry.row.stop, entry.row.stopConfirmation).map { target, confirmation in
                                        SubagentRowStop(confirmation: confirmation, stopping: stoppingAgentIDs.contains(target.subagentID)) { onStop(target) }
                                    },
                                    details: detailsByIndex[entry.index],
                                    providerDriver: providerDriverByIndex[entry.index]
                                )
                                Rectangle()
                                    .fill(palette.hairlineColor)
                                    .frame(height: 0.5)
                            }
                        }
                    }
                    // RN ThreadAgentsSheet.tsx:120-123: the list pads 20pt and each row's border sits inside it.
                    .padding(.horizontal, 20)
                }
            }
        }
        .background(palette.sheet.color)
    }


    @ViewBuilder
    private func agentSheetList<Content: View>(@ViewBuilder content: () -> Content) -> some View {
        #if os(iOS)
        ScrollView { content() }
        #else
        content()
        #endif
    }
}

extension AgentStopTarget {
    /// The subagent a stop request names (threadAgentsPresentation.ts:237-258).
    var subagentID: String {
        switch self {
        case .workflow(_, let id), .agent(_, let id): id
        }
    }
}

private func zip2<A, B>(_ a: A?, _ b: B?) -> (A, B)? {
    guard let a, let b else { return nil }
    return (a, b)
}

/// RN `thread-list-v2-group-rows.tsx:16-20` `DOT_CLASS`:
/// `attention` = adaptive-blue-600-400, `finished` = adaptive-emerald-600-400, `working` = foreground-muted (nil).
func launchStateDotHex(_ state: LaunchChildState, dark: Bool) -> GoatHexColor? {
    switch state {
    case .attention: GoatHexColor(hex: dark ? 0x60A5FA : 0x2563EB)
    case .finished: GoatHexColor(hex: dark ? 0x34D399 : 0x059669)
    case .working: nil
    }
}

struct LaunchStateDot: View {
    var state: LaunchChildState
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        Circle()
            .fill(launchStateDotHex(state, dark: colorScheme == .dark)?.color ?? palette.foregroundMuted.color)
            .frame(width: 6, height: 6)
            .accessibilityHidden(true)
    }
}

public struct ThreadLaunchGroupRowView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.locale) private var locale
    private let label: String
    private let states: [LaunchChildState]
    private let depth: Int
    private let expanded: Bool
    private let disabled: Bool
    private let showsTrailingDivider: Bool
    private let soleChildKind: ThreadChildKind?
    private let onToggle: () -> Void

    public init(
        label: String,
        states: [LaunchChildState],
        depth: Int,
        expanded: Bool,
        disabled: Bool = false,
        showsTrailingDivider: Bool = false,
        soleChildKind: ThreadChildKind? = nil,
        onToggle: @escaping () -> Void
    ) {
        self.label = label
        self.states = states
        self.depth = depth
        self.expanded = expanded
        self.disabled = disabled
        self.showsTrailingDivider = showsTrailingDivider
        self.soleChildKind = soleChildKind
        self.onToggle = onToggle
    }

    private var clampedDepth: Int {
        min(max(depth, 0), LaunchFoldConstants.maxIndent)
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public var body: some View {
        let isKo = GoatL10n.isKoreanLocale(effectiveLocale)
        VStack(spacing: 0) {
            Button(action: onToggle) {
                HStack(spacing: 0) {
                    if clampedDepth > 0 {
                        LaunchIndentGuideView(depth: clampedDepth)
                    }
                    HStack(spacing: 6) {
                        Image(systemName: expanded ? "chevron.down" : "chevron.right")
                            .font(.system(size: 10, weight: .semibold))
                            .foregroundStyle(palette.iconMuted.color)
                            .frame(width: 11)
                        if let soleChildKind {
                            let style = ThreadChildKindBadgeStyle.resolve(for: soleChildKind, isDark: colorScheme == .dark)
                            Image(systemName: soleChildKind.systemImage)
                                .font(.system(size: 10.5, weight: .semibold))
                                .foregroundStyle(style.foreground.color)
                                .accessibilityHidden(true)
                        }
                        Text(label)
                            .font(GoatL10n.font(size: 12, weight: .medium, locale: effectiveLocale))
                            .monospacedDigit()
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                        if !states.isEmpty {
                            HStack(spacing: 3) {
                                ForEach(Array(states.enumerated()), id: \.offset) { _, state in
                                    LaunchStateDot(state: state)
                                }
                            }
                            .padding(.leading, 2)
                        }
                    }
                    .padding(.horizontal, 10)
                    .padding(.vertical, 5)
                    .background(palette.groupedCard.color, in: Capsule())
                    .overlay(
                        Capsule()
                            .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                    )
                    Spacer(minLength: 0)
                }
                .padding(.leading, 20)
                .padding(.trailing, 20)
                .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(disabled)
            .opacity(disabled ? 0.5 : 1)
            .accessibilityLabel(foldAccessibilityLabel(isKo: isKo))
            .accessibilityValue(isKo ? (expanded ? "펼쳐짐" : "접힘") : (expanded ? "Expanded" : "Collapsed"))
            .accessibilityHint(foldAccessibilityHint(isKo: isKo))

            if showsTrailingDivider {
                Rectangle()
                    .fill(palette.hairlineColor)
                    .frame(height: GoatTokens.Layout.hairlineWidth)
                    .padding(.leading, 20 + CGFloat(clampedDepth * LaunchFoldConstants.indent))
            }
        }
    }

    private func foldAccessibilityLabel(isKo: Bool) -> String {
        switch soleChildKind {
        case .subagent:
            return isKo ? "서브에이전트: \(label)" : "Subagents: \(label)"
        case .subthread:
            return isKo ? "하위 스레드: \(label)" : "Subthreads: \(label)"
        case .sideChat, nil:
            return isKo ? "하위 항목: \(label)" : "Subthreads and subagents: \(label)"
        }
    }

    private func foldAccessibilityHint(isKo: Bool) -> String {
        switch soleChildKind {
        case .subagent:
            return isKo
                ? (expanded ? "서브에이전트를 접습니다." : "서브에이전트를 펼칩니다.")
                : (expanded ? "Collapses this thread's subagents." : "Expands this thread's subagents.")
        case .subthread:
            return isKo
                ? (expanded ? "하위 스레드를 접습니다." : "하위 스레드를 펼칩니다.")
                : (expanded ? "Collapses this thread's launched subthreads." : "Expands this thread's launched subthreads.")
        case .sideChat, nil:
            return isKo
                ? (expanded ? "하위 스레드와 서브에이전트를 접습니다." : "하위 스레드와 서브에이전트를 펼칩니다.")
                : (expanded ? "Collapses this thread's subthreads and subagents." : "Expands this thread's subthreads and subagents.")
        }
    }
}

public struct ThreadLaunchMoreRowView: View {
    @Environment(\.goatPalette) private var palette
    private let hidden: Int
    private let depth: Int
    private let onShowMore: () -> Void

    public init(hidden: Int, depth: Int, onShowMore: @escaping () -> Void) {
        self.hidden = hidden
        self.depth = depth
        self.onShowMore = onShowMore
    }

    private var clampedDepth: Int {
        min(max(depth, 0), LaunchFoldConstants.maxIndent)
    }

    public var body: some View {
        let label = launchMoreLabel(hidden: hidden)
        Button(action: onShowMore) {
            HStack(spacing: 0) {
                LaunchIndentGuideView(depth: clampedDepth + 1)
                Text(label.text)
                    .agentText(size: 12, weight: .medium, relativeTo: .caption, digits: true)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.leading, 4)
                Spacer(minLength: 0)
            }
            .padding(.leading, 20)
            .padding(.trailing, 20)
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label.accessibility)
    }
}

/// Subtle vertical 0.5pt guide hairlines drawn in the leading gutter of nested child rows.
public struct LaunchIndentGuideView: View {
    @Environment(\.goatPalette) private var palette
    public let depth: Int

    public init(depth: Int) {
        self.depth = depth
    }

    public var body: some View {
        let levels = min(max(depth, 0), LaunchFoldConstants.maxIndent)
        HStack(spacing: 0) {
            ForEach(0..<levels, id: \.self) { _ in
                HStack(spacing: 0) {
                    Rectangle()
                        .fill(palette.hairlineColor)
                        .frame(width: GoatTokens.Layout.hairlineWidth)
                        .padding(.leading, 5)
                    Spacer(minLength: 0)
                }
                .frame(width: CGFloat(LaunchFoldConstants.indent))
            }
        }
        .accessibilityHidden(true)
    }
}
