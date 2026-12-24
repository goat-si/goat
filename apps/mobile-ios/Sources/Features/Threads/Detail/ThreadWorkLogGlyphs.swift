import SwiftUI

/// The six work-log micro-glyphs (`apps/mobile/src/features/threads/WorkLogMicroGlyph.tsx`): 14×14 box, 1.5pt
/// round strokes, one ink. SF Symbols stand in where RN uses them.
public struct ThreadWorkLogGlyphView: View {
    public let glyph: ThreadWorkLogGlyph
    public let color: Color

    public init(_ glyph: ThreadWorkLogGlyph, color: Color) {
        self.glyph = glyph
        self.color = color
    }

    public var body: some View {
        switch glyph {
        case .symbol(let name):
            Image(systemName: name)
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(color)
                .frame(width: 14, height: 14)
        default:
            ZStack {
                MicroGlyphStroke(glyph: glyph)
                    .stroke(color, style: StrokeStyle(lineWidth: 1.5, lineCap: .round, lineJoin: .round))
                if glyph == .thought {
                    Circle().fill(color).frame(width: 2.9, height: 2.9)
                }
            }
            .frame(width: 14, height: 14)
            .accessibilityHidden(true)
        }
    }
}

private struct MicroGlyphStroke: Shape {
    let glyph: ThreadWorkLogGlyph

    func path(in rect: CGRect) -> Path {
        let scale = min(rect.width, rect.height) / 14
        func p(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: rect.minX + x * scale, y: rect.minY + y * scale) }
        func circle(_ cx: CGFloat, _ cy: CGFloat, _ r: CGFloat) -> CGRect {
            CGRect(x: rect.minX + (cx - r) * scale, y: rect.minY + (cy - r) * scale, width: 2 * r * scale, height: 2 * r * scale)
        }
        var path = Path()
        switch glyph {
        case .command:
            path.move(to: p(2.75, 4.25)); path.addLine(to: p(6, 7)); path.addLine(to: p(2.75, 9.75))
            path.move(to: p(7.25, 10.25)); path.addLine(to: p(11.25, 10.25))
        case .thought:
            path.addEllipse(in: circle(7, 7, 4.5))
        case .fanout:
            path.addEllipse(in: circle(3.25, 7, 1.35))
            path.addEllipse(in: circle(10.75, 3.75, 1.35))
            path.addEllipse(in: circle(10.75, 10.25, 1.35))
            path.move(to: p(4.6, 6.4)); path.addLine(to: p(9.4, 4.3))
            path.move(to: p(4.6, 7.6)); path.addLine(to: p(9.4, 9.7))
        case .file:
            path.move(to: p(4, 2.25)); path.addLine(to: p(8.25, 2.25)); path.addLine(to: p(10.75, 4.75))
            path.addLine(to: p(10.75, 11.75)); path.addLine(to: p(4, 11.75)); path.closeSubpath()
            path.move(to: p(8.25, 2.25)); path.addLine(to: p(8.25, 4.75)); path.addLine(to: p(10.75, 4.75))
        case .diff:
            path.move(to: p(7, 2.75)); path.addLine(to: p(7, 8.25))
            path.move(to: p(4.25, 5.5)); path.addLine(to: p(9.75, 5.5))
            path.move(to: p(4.25, 11)); path.addLine(to: p(9.75, 11))
        case .search:
            path.addEllipse(in: circle(6.25, 6.25, 3.6))
            path.move(to: p(9, 9)); path.addLine(to: p(11.5, 11.5))
        case .symbol:
            break
        }
        return path
    }
}

private struct ThreadFeedStaticRenderingKey: EnvironmentKey {
    static let defaultValue = false
}

public extension EnvironmentValues {
    /// Headless renders (`ImageRenderer`) draw scroll views empty; when set, nested scroll boxes lay their
    /// content out inline, clipped to the same height. Used only for pull request evidence renders.
    var threadFeedStaticRendering: Bool {
        get { self[ThreadFeedStaticRenderingKey.self] }
        set { self[ThreadFeedStaticRenderingKey.self] = newValue }
    }
}

/// A nested vertical scroll box that hugs its content up to a height cap (output, diffs).
struct ThreadFeedScrollBox<Content: View>: View {
    @Environment(\.threadFeedStaticRendering) private var staticRendering
    let maxHeight: CGFloat
    @ViewBuilder let content: () -> Content

    var body: some View {
        if staticRendering {
            content()
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxHeight: maxHeight, alignment: .top)
                .clipped()
        } else {
            ScrollView(.vertical) { content() }
                .frame(maxHeight: maxHeight)
                .fixedSize(horizontal: false, vertical: true)
        }
    }
}

/// Work-log geometry (`features/threads/work-log-layout.tsx`, `lib/layout.ts:38`).
public enum ThreadWorkLogMetrics {
    public static let rowMinHeight: CGFloat = 28
    public static let expandableRowMinHeight: CGFloat = 44
    public static let iconSlot: CGFloat = 24
    public static let iconGap: CGFloat = 6
    public static let rowGap: CGFloat = 1
    public static let blockBottomMargin: CGFloat = 4
    public static let groupMaxHeight: CGFloat = 256
    /// RN `ThreadWorkLog` reasoning-only group detail (`max-h-96`, `thread-work-log.tsx:587`).
    public static let reasoningGroupMaxHeight: CGFloat = 384
    public static let groupEdgeFadeHeight: CGFloat = 12
    public static let detailMaxHeight: CGFloat = 240
    public static let detailIndent: CGFloat = 28
    public static let turnFoldHeight: CGFloat = 44
    /// `MOTION_TOKENS.durations.disclosureMs` (`packages/motion/src/tokens.ts:11`).
    public static let disclosureAnimation = Animation.easeInOut(duration: 0.18)
    public static let labelFont = Font.system(.subheadline)
    /// Read each time, so commands and output follow the system text size and Settings > Appearance > Text size.
    public static var detailFont: Font { .system(size: ThreadRNFeedStyle.scaled(12), design: .monospaced) }
}

/// Chevron that turns as its row opens (`ThreadDisclosureChevron`, `thread-work-log.tsx:214-252`).
public struct ThreadDisclosureChevronView: View {
    public enum Direction { case right, down }
    public let isExpanded: Bool
    public let direction: Direction
    public let size: CGFloat
    public let color: Color

    public init(isExpanded: Bool, direction: Direction, size: CGFloat, color: Color) {
        self.isExpanded = isExpanded
        self.direction = direction
        self.size = size
        self.color = color
    }

    public var body: some View {
        Image(systemName: direction == .right ? "chevron.right" : "chevron.down")
            .font(.system(size: size * 0.82, weight: .semibold))
            .foregroundStyle(color)
            .frame(width: size, height: size)
            .rotationEffect(.degrees(isExpanded ? (direction == .right ? 90 : 180) : 0))
            .animation(ThreadWorkLogMetrics.disclosureAnimation, value: isExpanded)
            .accessibilityHidden(true)
    }
}

/// A live label with one sweep of highlight (RN `ShimmeringWorkContent`, `thread-work-log.tsx:307-428`).
/// The sweep is a repeating Core Animation offset on a mask, so the row's body is not re-evaluated per frame;
/// Reduce Motion and non-active `scenePhase` (background/inactive) pause and tear down the animation.
public struct ThreadShimmerLabel: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.goatPalette) private var palette
    public let text: String
    public let glyph: ThreadWorkLogGlyph?
    @Environment(\.workspaceTabActive) private var tabActive
    /// Told when the sweep starts and stops. A window without a display draws no frames to see it by.
    var onSweepChange: ((Bool) -> Void)?
    @State private var sweep = false
    @State private var isOnScreen = false

    public init(_ text: String, glyph: ThreadWorkLogGlyph?) {
        self.text = text
        self.glyph = glyph
    }

    /// The label sweeps only where someone can see it. A repeating animation costs the app every frame.
    public nonisolated static func shouldAnimate(
        reduceMotion: Bool, scenePhase: ScenePhase, tabActive: Bool = true, isOnScreen: Bool = true
    ) -> Bool {
        !reduceMotion && scenePhase == .active && tabActive && isOnScreen
    }

    private var isAnimating: Bool {
        Self.shouldAnimate(reduceMotion: reduceMotion, scenePhase: scenePhase, tabActive: tabActive, isOnScreen: isOnScreen)
    }

    public var body: some View {
        content(ink: palette.foregroundMuted.color)
            .overlay {
                if isAnimating {
                    GeometryReader { proxy in
                        content(ink: palette.foreground.color)
                            .mask {
                                LinearGradient(
                                    stops: [
                                        .init(color: .clear, location: 0),
                                        .init(color: .black.opacity(0.55), location: 0.35),
                                        .init(color: .black, location: 0.5),
                                        .init(color: .black.opacity(0.55), location: 0.65),
                                        .init(color: .clear, location: 1),
                                    ],
                                    startPoint: .leading,
                                    endPoint: .trailing
                                )
                                .frame(width: 72)
                                .offset(x: sweep ? proxy.size.width : -72)
                                .frame(maxWidth: .infinity, alignment: .leading)
                            }
                    }
                    .allowsHitTesting(false)
                    .accessibilityHidden(true)
                }
            }
            .onAppear { isOnScreen = true }
            .onDisappear { isOnScreen = false }
            .onChange(of: isAnimating) { _, active in
                syncAnimation(active: active)
            }
    }

    private func syncAnimation(active: Bool) {
        onSweepChange?(active)
        if active {
            sweep = false
            withAnimation(.linear(duration: 1.4).delay(0.4).repeatForever(autoreverses: false)) {
                sweep = true
            }
        } else {
            // Ended as GoatBotActiveWorkPill ends its pulse: an animation without a duration takes the place of the one that repeats.
            withAnimation(.linear(duration: 0)) { sweep = false }
        }
    }

    private func content(ink: Color) -> some View {
        HStack(spacing: ThreadWorkLogMetrics.iconGap) {
            if let glyph {
                ThreadWorkLogGlyphView(glyph, color: ink)
                    .frame(width: ThreadWorkLogMetrics.iconSlot, height: ThreadWorkLogMetrics.iconSlot)
            }
            Text(text)
                .font(ThreadWorkLogMetrics.labelFont)
                .foregroundStyle(ink)
                .lineLimit(1)
                .truncationMode(.tail)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

extension ThreadFeedActivity {
    /// RN row icon (`workRowSymbolName` and `thread-work-log.tsx:1260-1268`).
    var rowGlyph: ThreadWorkLogGlyph {
        switch kind {
        case .reasoning: return .thought
        case .error: return .symbol("exclamationmark.circle")
        case .subagent: return .fanout
        case .fileChange: return .diff
        case .approvalRequest: return .symbol("lock")
        // RN draws a question with the message icon (`lib/threadActivityIcons.ts:77-80`).
        case .notification, .handoff, .humanHandoff, .userInputRequest: return .symbol("bubble.left")
        case .systemNotice: return .symbol("exclamationmark.triangle")
        default: break
        }
        switch action {
        case .command: return .command
        case .edit: return .diff
        case .read, .list: return .file
        case .search, .codeSearch, .browser: return .search
        case .device: return .symbol("iphone")
        case .threadCreate: return .symbol("bubble.left")
        case .other, .update: return .fanout
        }
    }
}

