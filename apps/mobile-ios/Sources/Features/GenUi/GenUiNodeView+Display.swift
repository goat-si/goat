import SwiftUI

/// RN GenUiNodeView.tsx:401-579: heading, text, badge, metric, key_value, table, code, progress, callout and list.
extension GenUiNodeView {
    @ViewBuilder
    var displayOrInput: some View {
        switch node {
        case .heading(_, let text, let level):
            Text(textOverride ?? text)
                .font(.system(size: level == 1 ? 18 : level == 3 ? 14 : 16, weight: .semibold))
                .foregroundStyle(palette.foreground.color)
                .accessibilityAddTraits(.isHeader)
        case .text(_, let text, let style, let tone):
            let quiet = style == .caption || style == .muted
            Text(textOverride ?? text)
                .font(.system(size: quiet ? 12 : 14, design: style == .mono ? .monospaced : .default))
                .foregroundStyle(quiet ? palette.foregroundMuted.color : GenUiStyle.tone(tone, palette))
        case .badge(_, let label, let tone):
            Text(textOverride ?? label)
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(GenUiStyle.tone(tone, palette))
                .padding(.horizontal, 12)
                .frame(minHeight: 48)
                .background(tone == .danger ? GenUiStyle.dangerSurface(palette) : GenUiStyle.subtle(palette),
                            in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .strokeBorder(tone == .danger ? GenUiStyle.dangerBorder(palette) : palette.border.color, lineWidth: 1))
        case .metric(_, let label, let value, let delta, let unit):
            VStack(alignment: .leading, spacing: 4) {
                Text(label).font(.system(size: 12)).foregroundStyle(palette.foregroundMuted.color)
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text(textOverride ?? value).font(.system(size: 18, weight: .semibold)).monospacedDigit()
                        .foregroundStyle(palette.foreground.color)
                    if let unit { Text(unit).font(.system(size: 12)).foregroundStyle(palette.foregroundMuted.color) }
                    if let delta { Text(delta).font(.system(size: 12, weight: .medium)).foregroundStyle(palette.foreground.color) }
                }
            }
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(GenUiStyle.subtle(palette), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(palette.border.color, lineWidth: 1))
        case .keyValue(_, let items):
            VStack(alignment: .leading, spacing: 8) {
                ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                    HStack(alignment: .top, spacing: 12) {
                        Text(item.key).font(.system(size: 12)).foregroundStyle(palette.foregroundMuted.color)
                            .frame(maxWidth: .infinity, alignment: .leading)
                        Text(item.value).font(.system(size: 12, design: item.mono == true ? .monospaced : .default)).monospacedDigit()
                            .foregroundStyle(palette.foreground.color).multilineTextAlignment(.trailing)
                            .frame(maxWidth: .infinity, alignment: .trailing)
                    }
                    .padding(.bottom, 8)
                    .overlay(alignment: .bottom) { Rectangle().fill(palette.border.color).frame(height: 1) }
                }
            }
        case .table(_, let columns, let rows, let caption):
            GenUiTableView(columns: columns, rows: rows, caption: caption, palette: palette)
        case .code(let id, let code, let language, let copyable):
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: 8) {
                    Text(language ?? "").font(.system(size: 12, design: .monospaced)).foregroundStyle(palette.foregroundMuted.color)
                    Spacer(minLength: 0)
                    if copyable != false {
                        Button { context.onCopyInline(textOverride ?? code) } label: {
                            Text(context.copy.copyLabel).font(.system(size: 12, weight: .medium)).foregroundStyle(palette.foreground.color)
                                .padding(.horizontal, 8)
                                .frame(minWidth: 48, minHeight: 48)
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .disabled(disabled)
                        .accessibilityIdentifier("genui-code-copy-\(id)")
                    }
                }
                .padding(.horizontal, 12)
                .frame(minHeight: 48)
                .overlay(alignment: .bottom) { Rectangle().fill(palette.border.color).frame(height: 1) }
                GenUiHorizontalScroll {
                    Text(textOverride ?? code).font(.system(size: 12, design: .monospaced)).foregroundStyle(palette.foreground.color)
                        .textSelection(.enabled)
                        .fixedSize()
                        .padding(12)
                }
            }
            .background(GenUiStyle.subtle(palette), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(palette.border.color, lineWidth: 1))
            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        case .progress(_, let value, let max, let label):
            let percent = GenUiMeter.progressPercent(value: value, max: max)
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 8) {
                    Text(textOverride ?? label ?? "").font(.system(size: 12, weight: .medium)).foregroundStyle(palette.foreground.color)
                    Spacer(minLength: 0)
                    Text("\(percent)%").font(.system(size: 12)).monospacedDigit().foregroundStyle(palette.foregroundMuted.color)
                }
                GenUiBarView(fraction: Double(percent) / 100, palette: palette)
                    .accessibilityElement()
                    .accessibilityLabel(Text(textOverride ?? label ?? ""))
                    .accessibilityValue(Text("\(percent)%"))
            }
        case .callout(_, let title, let body, let tone):
            VStack(alignment: .leading, spacing: 4) {
                if let title {
                    Text(title).font(.system(size: 12, weight: .semibold)).foregroundStyle(GenUiStyle.tone(tone, palette))
                }
                Text(textOverride ?? body).font(.system(size: 14)).foregroundStyle(palette.foreground.color)
            }
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(tone == .danger ? GenUiStyle.dangerSurface(palette) : GenUiStyle.subtle(palette),
                        in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(tone == .danger ? GenUiStyle.dangerBorder(palette) : palette.border.color, lineWidth: 1))
            .accessibilityElement(children: .combine)
        case .list(_, let style, let items):
            VStack(alignment: .leading, spacing: 4) {
                ForEach(Array(items.enumerated()), id: \.offset) { index, item in
                    HStack(spacing: 8) {
                        Text(GenUiMeter.listMarker(style: style, index: index, checked: item.checked))
                            .font(.system(size: 12)).foregroundStyle(palette.foregroundMuted.color)
                            .frame(width: 32, alignment: .leading)
                        Text(item.text).font(.system(size: 14)).foregroundStyle(palette.foreground.color)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .frame(minHeight: 48)
                }
            }
        default:
            inputView
        }
    }
}

/// Numbers the node views draw, finite and in range whatever the card says.
enum GenUiMeter {
    /// RN progress: the value against max (100 when absent or not positive), rounded and clamped to 0...100.
    static func progressPercent(value: Double, max: Double?) -> Int {
        let limit = (max ?? 0) > 0 && (max ?? 0).isFinite ? max! : 100
        let ratio = value / limit * 100
        guard !ratio.isNaN else { return 0 }
        return Int(Swift.max(0, Swift.min(100, ratio.rounded())))
    }

    /// RN list markers: "1.", "[x]" or "[ ]", or "-".
    static func listMarker(style: GenUiListStyle?, index: Int, checked: Bool?) -> String {
        switch style {
        case .ordered?: "\(index + 1)."
        case .checklist?: checked == true ? "[x]" : "[ ]"
        default: "-"
        }
    }
}

/// A horizontal scroll view, laid out inline in headless renders (which draw scroll views empty).
struct GenUiHorizontalScroll<Content: View>: View {
    @Environment(\.threadFeedStaticRendering) private var staticRendering
    @ViewBuilder let content: () -> Content

    var body: some View {
        if staticRendering {
            content().frame(maxWidth: .infinity, alignment: .leading).clipped()
        } else {
            ScrollView(.horizontal, showsIndicators: false) { content() }
        }
    }
}

/// An 8-point track with a fill; the fraction is clamped to 0...1 and a non-finite one draws empty.
struct GenUiBarView: View {
    let fraction: Double
    let palette: GoatColorPalette

    var body: some View {
        let clamped = fraction.isFinite ? Swift.max(0, Swift.min(1, fraction)) : 0
        GeometryReader { proxy in
            ZStack(alignment: .leading) {
                Capsule().fill(GenUiStyle.subtleStrong(palette))
                Capsule().fill(palette.primary.color).frame(width: proxy.size.width * clamped)
            }
        }
        .frame(height: 8)
    }
}

struct GenUiTableView: View {
    let columns: [GenUiTableColumn]
    let rows: [[String]]
    let caption: String?
    let palette: GoatColorPalette

    var body: some View {
        GenUiHorizontalScroll {
            VStack(alignment: .leading, spacing: 0) {
                if let caption {
                    Text(caption).font(.system(size: 12)).foregroundStyle(palette.foregroundMuted.color).padding(8)
                }
                HStack(spacing: 0) {
                    ForEach(Array(columns.enumerated()), id: \.offset) { _, column in
                        cell(column.label, column: column, weight: .semibold)
                    }
                }
                .background(GenUiStyle.subtle(palette))
                .overlay(alignment: .bottom) { Rectangle().fill(palette.border.color).frame(height: 1) }
                ForEach(Array(rows.enumerated()), id: \.offset) { _, row in
                    HStack(spacing: 0) {
                        ForEach(Array(columns.enumerated()), id: \.offset) { index, column in
                            cell(index < row.count ? row[index] : "", column: column, weight: .regular)
                        }
                    }
                    .overlay(alignment: .bottom) { Rectangle().fill(palette.border.color).frame(height: 1) }
                }
            }
            .frame(minWidth: CGFloat(columns.count) * 112, alignment: .leading)
        }
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(palette.border.color, lineWidth: 1))
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
    }

    private func cell(_ text: String, column: GenUiTableColumn, weight: Font.Weight) -> some View {
        let alignment: Alignment = column.align == .end ? .trailing : column.align == .center ? .center : .leading
        let label = Text(text).font(.system(size: 12, weight: weight)).foregroundStyle(palette.foreground.color)
            .multilineTextAlignment(column.align == .end ? .trailing : column.align == .center ? .center : .leading)
        return Group {
            if column.numeric == true { label.monospacedDigit() } else { label }
        }
        .padding(8)
        .frame(minWidth: 112, maxWidth: .infinity, minHeight: 48, alignment: alignment)
    }
}

