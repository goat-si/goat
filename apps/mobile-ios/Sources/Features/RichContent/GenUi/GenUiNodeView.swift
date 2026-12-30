import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// RN GenUiNodeView.tsx: one node of a card and its children. Layout nodes are here; display and input nodes are in
/// GenUiNodeView+Display.swift and GenUiNodeView+Inputs.swift.
struct GenUiNodeView: View {
    let node: GenUiNode
    let context: GenUiNodeContext

    var body: some View {
        if !context.evaluated.hiddenNodeIds.contains(node.id) {
            content
        }
    }

    var disabled: Bool { !context.interactive || context.evaluated.disabledNodeIds.contains(node.id) }
    var textOverride: String? { context.evaluated.textOverrides[node.id] }
    var palette: GoatColorPalette { context.palette }

    @ViewBuilder
    private var content: some View {
        switch node {
        case .stack(_, let direction, let gap, let align, let justify, let wrap, let children):
            GenUiStackView(children: children, direction: direction ?? .vertical, spacing: GenUiStyle.gap(gap),
                           align: align ?? .stretch, justify: justify ?? .start, wrap: wrap == true, context: context)
        case .grid(_, let columns, let gap, let children):
            GenUiGridView(requested: columns, spacing: GenUiStyle.gap(gap), children: children, context: context)
        case .section(_, let title, let collapsible, let defaultCollapsed, let children):
            GenUiSectionView(title: title, collapsible: collapsible == true, defaultCollapsed: defaultCollapsed == true,
                             disabled: disabled, children: children, context: context)
        case .divider(_, let label):
            HStack(spacing: 8) {
                Rectangle().fill(palette.border.color).frame(height: 1)
                if let label {
                    Text(textOverride ?? label).font(.system(size: 12, weight: .medium)).foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize()
                    Rectangle().fill(palette.border.color).frame(height: 1)
                }
            }
            .frame(minHeight: 48)
        case .spacer(_, let size):
            Color.clear.frame(height: GenUiStyle.gap(size))
        case .tabs(let id, let stateKey, let tabs):
            GenUiTabsView(id: id, stateKey: stateKey, tabs: tabs, disabled: disabled, context: context)
        default:
            displayOrInput
        }
    }
}

/// The RN class values the node views use, on the native palette.
enum GenUiStyle {
    /// RN GAP (GenUiNodeView.tsx:23).
    static func gap(_ spacing: GenUiSpacing?) -> CGFloat {
        switch spacing ?? .default {
        case .compact: 6
        case .default: 10
        case .relaxed: 16
        }
    }

    /// RN bg-subtle and bg-subtle-strong.
    static func subtle(_ palette: GoatColorPalette) -> Color { palette.groupedCard.color }
    static func subtleStrong(_ palette: GoatColorPalette) -> Color { palette.recessedTray.color }
    static func dangerSurface(_ palette: GoatColorPalette) -> Color { palette.danger.color.opacity(0.12) }
    static func dangerBorder(_ palette: GoatColorPalette) -> Color { palette.danger.color.opacity(0.45) }

    /// RN toneClass (GenUiNodeView.tsx:44-55).
    static func tone(_ tone: GenUiTone?, _ palette: GoatColorPalette) -> Color {
        switch tone {
        case .muted?: palette.foregroundMuted.color
        case .info?: palette.focus.color
        case .danger?: palette.danger.color
        default: palette.foreground.color
        }
    }

    /// RN genUiGridColumns (GenUiNodeView.tsx:86-88): at most 2 columns on a window narrower than 380 points.
    static func gridColumns(requested: Int, windowWidth: CGFloat) -> Int {
        max(1, min(windowWidth < 380 ? 2 : 4, requested))
    }
}

private struct GenUiWindowWidthKey: EnvironmentKey {
    static let defaultValue: CGFloat? = nil
}

extension EnvironmentValues {
    /// The window width the grid clamp reads (RN useWindowDimensions); set by headless renders and tests.
    var genUiWindowWidth: CGFloat? {
        get { self[GenUiWindowWidthKey.self] }
        set { self[GenUiWindowWidthKey.self] = newValue }
    }
}

struct GenUiStackView: View {
    let children: [GenUiNode]
    let direction: GenUiDirection
    let spacing: CGFloat
    let align: GenUiAlign
    let justify: GenUiJustify
    let wrap: Bool
    let context: GenUiNodeContext

    var body: some View {
        if direction == .vertical {
            VStack(alignment: horizontalAlignment, spacing: spacing) {
                ForEach(Array(children.enumerated()), id: \.offset) { _, child in
                    if align == .stretch {
                        GenUiNodeView(node: child, context: context).frame(maxWidth: .infinity, alignment: .leading)
                    } else {
                        GenUiNodeView(node: child, context: context)
                    }
                }
            }
            .frame(maxWidth: .infinity, alignment: frameAlignment)
        } else if wrap {
            GenUiFlowLayout(spacing: spacing) {
                ForEach(Array(children.enumerated()), id: \.offset) { _, child in
                    GenUiNodeView(node: child, context: context)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        } else {
            HStack(alignment: verticalAlignment, spacing: spacing) {
                if justify == .end || justify == .center { Spacer(minLength: 0) }
                ForEach(Array(children.enumerated()), id: \.offset) { index, child in
                    if justify == .between, index > 0 { Spacer(minLength: 0) }
                    GenUiNodeView(node: child, context: context)
                }
                if justify == .start || justify == .center { Spacer(minLength: 0) }
            }
        }
    }

    private var horizontalAlignment: HorizontalAlignment {
        switch align {
        case .center: .center
        case .end: .trailing
        case .start, .stretch: .leading
        }
    }

    private var frameAlignment: Alignment {
        switch align {
        case .center: .center
        case .end: .trailing
        case .start, .stretch: .leading
        }
    }

    private var verticalAlignment: VerticalAlignment {
        switch align {
        case .center: .center
        case .end: .bottom
        case .start, .stretch: .top
        }
    }
}

/// A horizontal stack that wraps to new lines (RN flexWrap: "wrap").
struct GenUiFlowLayout: Layout {
    let spacing: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let rows = arrange(width: proposal.width ?? .infinity, subviews: subviews)
        let width = rows.map(\.width).max() ?? 0
        let height = rows.map(\.height).reduce(0, +) + spacing * CGFloat(max(0, rows.count - 1))
        return CGSize(width: proposal.width ?? width, height: height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var y = bounds.minY
        for row in arrange(width: bounds.width, subviews: subviews) {
            var x = bounds.minX
            for index in row.indices {
                let size = subviews[index].sizeThatFits(.unspecified)
                subviews[index].place(at: CGPoint(x: x, y: y), proposal: ProposedViewSize(size))
                x += size.width + spacing
            }
            y += row.height + spacing
        }
    }

    private struct Row { var indices: [Int] = []; var width: CGFloat = 0; var height: CGFloat = 0 }

    private func arrange(width: CGFloat, subviews: Subviews) -> [Row] {
        var rows: [Row] = []
        var current = Row()
        for index in subviews.indices {
            let size = subviews[index].sizeThatFits(.unspecified)
            let next = current.indices.isEmpty ? size.width : current.width + spacing + size.width
            if !current.indices.isEmpty, next > width {
                rows.append(current)
                current = Row()
            }
            current.width = current.indices.isEmpty ? size.width : current.width + spacing + size.width
            current.height = max(current.height, size.height)
            current.indices.append(index)
        }
        if !current.indices.isEmpty { rows.append(current) }
        return rows
    }
}

struct GenUiGridView: View {
    @Environment(\.genUiWindowWidth) private var windowWidth
    let requested: Int
    let spacing: CGFloat
    let children: [GenUiNode]
    let context: GenUiNodeContext

    var body: some View {
        let columns = GenUiStyle.gridColumns(requested: requested, windowWidth: windowWidth ?? Self.currentWindowWidth())
        let rows = stride(from: 0, to: children.count, by: columns).map { Array(children[$0..<min($0 + columns, children.count)]) }
        VStack(alignment: .leading, spacing: spacing) {
            ForEach(Array(rows.enumerated()), id: \.offset) { _, row in
                HStack(alignment: .top, spacing: spacing) {
                    ForEach(Array(row.enumerated()), id: \.offset) { _, child in
                        GenUiNodeView(node: child, context: context).frame(maxWidth: .infinity, alignment: .leading)
                    }
                    ForEach(0..<(columns - row.count), id: \.self) { _ in
                        Color.clear.frame(maxWidth: .infinity, maxHeight: 0)
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @MainActor
    static func currentWindowWidth() -> CGFloat {
        #if canImport(UIKit)
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        if let window = scenes.flatMap(\.windows).first(where: \.isKeyWindow) ?? scenes.first?.windows.first {
            return window.bounds.width
        }
        #endif
        return 1_024
    }
}

struct GenUiSectionView: View {
    let title: String
    let collapsible: Bool
    let defaultCollapsed: Bool
    let disabled: Bool
    let children: [GenUiNode]
    let context: GenUiNodeContext
    @State private var collapsed: Bool?

    var body: some View {
        let palette = context.palette
        let isCollapsed = collapsed ?? defaultCollapsed
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Text(title).font(.system(size: 14, weight: .semibold)).foregroundStyle(palette.foreground.color)
                    .frame(maxWidth: .infinity, alignment: .leading)
                if collapsible {
                    Button {
                        collapsed = !isCollapsed
                    } label: {
                        Text(isCollapsed ? context.copy.expandLabel : context.copy.collapseLabel)
                            .font(.system(size: 12, weight: .medium)).foregroundStyle(palette.foregroundMuted.color)
                            .padding(.horizontal, 12)
                            .frame(minWidth: 48, minHeight: 48)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .disabled(disabled)
                    .accessibilityValue(isCollapsed ? Text(context.copy.expandLabel) : Text(context.copy.collapseLabel))
                }
            }
            .frame(minHeight: 48)
            if !isCollapsed {
                VStack(alignment: .leading, spacing: 8) {
                    ForEach(Array(children.enumerated()), id: \.offset) { _, child in
                        GenUiNodeView(node: child, context: context).frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            }
        }
        .padding(12)
        .background(palette.card.color, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(palette.border.color, lineWidth: 1))
    }
}

struct GenUiTabsView: View {
    let id: String
    let stateKey: String?
    let tabs: [GenUiTabItem]
    let disabled: Bool
    let context: GenUiNodeContext
    @State private var localTab: String?

    /// RN TabsNodeView (GenUiNodeView.tsx:137-191): the bound state when it names a tab, else the tab picked here, else
    /// the first.
    static func activeTab(tabs: [GenUiTabItem], bound: GenUiStateValue?, local: String?) -> String {
        if case .string(let value)? = bound, tabs.contains(where: { $0.id == value }) { return value }
        if let local, tabs.contains(where: { $0.id == local }) { return local }
        return tabs.first?.id ?? ""
    }

    var body: some View {
        let palette = context.palette
        let active = Self.activeTab(tabs: tabs, bound: stateKey.flatMap { context.evaluated.values[$0] }, local: localTab)
        VStack(alignment: .leading, spacing: 8) {
            GenUiFlowLayout(spacing: 4) {
                ForEach(Array(tabs.enumerated()), id: \.offset) { _, tab in
                    let selected = tab.id == active
                    Button {
                        localTab = tab.id
                        if let stateKey { context.onStateChange(stateKey, .string(tab.id)) }
                    } label: {
                        Text(tab.label)
                            .font(.system(size: 12, weight: selected ? .semibold : .medium))
                            .foregroundStyle(selected ? palette.foreground.color : palette.foregroundMuted.color)
                            .padding(.horizontal, 12)
                            .frame(minWidth: 48, minHeight: 48)
                            .background(selected ? palette.card.color : Color.clear, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .disabled(disabled)
                    .accessibilityAddTraits(selected ? [.isSelected] : [])
                }
            }
            .padding(4)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(GenUiStyle.subtle(palette), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            if let tab = tabs.first(where: { $0.id == active }) {
                VStack(alignment: .leading, spacing: 8) {
                    ForEach(Array(tab.children.enumerated()), id: \.offset) { _, child in
                        GenUiNodeView(node: child, context: context).frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            }
        }
    }
}


extension GenUiNode {
    /// The node's id, which bindings and evaluated state are keyed by.
    var id: String {
        switch self {
        case .stack(let id, _, _, _, _, _, _), .grid(let id, _, _, _), .section(let id, _, _, _, _), .divider(let id, _),
             .spacer(let id, _), .tabs(let id, _, _), .heading(let id, _, _), .text(let id, _, _, _), .badge(let id, _, _),
             .metric(let id, _, _, _, _), .keyValue(let id, _), .table(let id, _, _, _), .code(let id, _, _, _),
             .progress(let id, _, _, _), .callout(let id, _, _, _), .list(let id, _, _), .button(let id, _, _, _, _),
             .textInput(let id, _, _, _, _, _), .select(let id, _, _, _), .toggle(let id, _, _, _),
             .slider(let id, _, _, _, _, _, _), .radioGroup(let id, _, _, _):
            return id
        }
    }
}
