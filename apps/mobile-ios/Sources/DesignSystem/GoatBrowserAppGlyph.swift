import Foundation
import SwiftUI

// MARK: - Canonical Browser & Interactive Surface Glyph Kinds

/// Canonical GOAT 2 browser, engine, and interactive surface vector glyphs.
///
/// Provenance (100% verbatim SVG paths, zero hand-approximations):
/// - `.browser`, `.computer`, `.phone`: `apps/mobile/src/components/ui/SurfaceUseIcons.tsx`
///   (rendered directly by `apps/mobile/src/features/threads/BrowserAppIcon.tsx` and mirrored in
///   `apps/web/src/components/icons/SurfaceUseIcons.tsx`).
/// - `.aside`, `.ego`: `apps/web/src/browser/BrowserEnginePill.tsx`.
/// - `.chrome`, `.safari`, `.arc`, `.edge`, `.firefox`, `.opera`, `.vivaldi`:
///   pinned `@tabler/icons@3.44.0` (`icons/outline/brand-*.svg`, MIT; empty `M0 0h24v24H0z` spacer stripped).
/// - Browsers without a repo-pinned vector asset (e.g. Brave, unknown) resolve cleanly to `.browser`.
public enum GoatBrowserAppKind: String, CaseIterable, Sendable, Equatable, Hashable {
    // Bespoke GOAT 2 interactive surface marks (BrowserAppIcon.tsx -> SurfaceUseIcons.tsx)
    case browser
    case computer
    case phone
    // GOAT 2 external browser engine marks (BrowserEnginePill.tsx)
    case aside
    case ego
    // Pinned @tabler/icons@3.44.0 browser vendor outline marks
    case chrome
    case safari
    case arc
    case edge
    case firefox
    case opera
    case vivaldi

    public var displayName: String {
        switch self {
        case .browser: return GoatL10n.sourceText("Browser")
        case .computer: return GoatL10n.sourceText("Computer")
        case .phone: return GoatL10n.sourceText("Phone")
        case .aside: return "Aside"
        case .ego: return "Ego"
        case .chrome: return "Chrome"
        case .safari: return "Safari"
        case .arc: return "Arc"
        case .edge: return "Edge"
        case .firefox: return "Firefox"
        case .opera: return "Opera"
        case .vivaldi: return "Vivaldi"
        }
    }

    /// Resolves a surface kind, browser engine ID, display name, or macOS/iOS bundle ID to a
    /// canonical vector glyph. Unknown browsers (including Brave, which has no repo-pinned SVG)
    /// fall back cleanly to `.browser` (the bespoke GOAT 2 `BrowserUseIcon`).
    public static func resolve(_ raw: String?) -> GoatBrowserAppKind {
        guard let raw else { return .browser }
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return .browser }

        let lowered = trimmed.lowercased()
        let compact = lowered.unicodeScalars
            .filter { CharacterSet.alphanumerics.contains($0) }
            .map(String.init)
            .joined()
        if let exact = Self.exactAliasMap[compact] {
            return exact
        }

        let tokens = lowered
            .components(separatedBy: CharacterSet.alphanumerics.inverted)
            .filter { !$0.isEmpty }
        for token in tokens {
            if let matched = Self.tokenAliasMap[token] {
                return matched
            }
        }
        return .browser
    }

    private static let exactAliasMap: [String: GoatBrowserAppKind] = [
        "browser": .browser,
        "builtin": .browser,
        "web": .browser,
        "globe": .browser,
        "brave": .browser,
        "bravebrowser": .browser,
        "combravebrowser": .browser,
        "computer": .computer,
        "desktop": .computer,
        "monitor": .computer,
        "phone": .phone,
        "mobile": .phone,
        "smartphone": .phone,
        "iphone": .phone,
        "android": .phone,
        "aside": .aside,
        "ego": .ego,
        "chrome": .chrome,
        "googlechrome": .chrome,
        "chromium": .chrome,
        "comgooglechrome": .chrome,
        "comgooglechromecanary": .chrome,
        "safari": .safari,
        "applesafari": .safari,
        "comapplesafari": .safari,
        "arc": .arc,
        "arcbrowser": .arc,
        "companythebrowserbrowser": .arc,
        "edge": .edge,
        "msedge": .edge,
        "microsoftedge": .edge,
        "commicrosoftedgemac": .edge,
        "firefox": .firefox,
        "mozillafirefox": .firefox,
        "orgmozillafirefox": .firefox,
        "opera": .opera,
        "operagx": .opera,
        "comoperasoftwareopera": .opera,
        "vivaldi": .vivaldi,
        "comvivaldivivaldi": .vivaldi,
    ]

    private static let tokenAliasMap: [String: GoatBrowserAppKind] = [
        "chrome": .chrome,
        "chromium": .chrome,
        "safari": .safari,
        "arc": .arc,
        "edge": .edge,
        "msedge": .edge,
        "firefox": .firefox,
        "opera": .opera,
        "vivaldi": .vivaldi,
        "aside": .aside,
        "ego": .ego,
        "computer": .computer,
        "desktop": .computer,
        "monitor": .computer,
        "phone": .phone,
        "smartphone": .phone,
        "browser": .browser,
    ]

    public var vectorAsset: GoatSVGVectorAsset {
        GoatBrowserAppVectorCatalog.asset(for: self)
    }
}

// MARK: - SwiftUI Shape & View

/// Pure SwiftUI `Shape` combining all monochrome-visible subpaths of a `GoatBrowserAppKind`.
public struct GoatBrowserAppGlyphShape: Shape {
    public let kind: GoatBrowserAppKind

    public init(kind: GoatBrowserAppKind) {
        self.kind = kind
    }

    public init(browser raw: String?) {
        self.kind = GoatBrowserAppKind.resolve(raw)
    }

    public func path(in rect: CGRect) -> Path {
        kind.vectorAsset.combinedMonochromePath(in: rect)
    }
}

/// Renders an official GOAT 2 browser, engine, or surface-use vector mark at any point size (`14pt`–`24pt`).
///
/// Defaults to `.monochrome` template rendering (`DESIGN.md` `PHIL-03`), inheriting `.foregroundStyle(...)`
/// cleanly across Light and Dark themes. Reuses the shared `GoatVectorAssetView` renderer (zero duplicate parsers).
public struct GoatBrowserAppGlyph: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var colorScheme

    public let kind: GoatBrowserAppKind
    public let size: CGFloat
    public let renderingMode: GoatGlyphRenderingMode
    public let isDecorative: Bool
    private let explicitAccessibilityLabel: String?

    public init(
        kind: GoatBrowserAppKind,
        size: CGFloat = 16,
        renderingMode: GoatGlyphRenderingMode = .monochrome,
        decorative: Bool = true,
        accessibilityLabel: String? = nil
    ) {
        self.kind = kind
        self.size = size
        self.renderingMode = renderingMode
        self.isDecorative = decorative
        self.explicitAccessibilityLabel = accessibilityLabel
    }

    public init(
        browser raw: String?,
        size: CGFloat = 16,
        renderingMode: GoatGlyphRenderingMode = .monochrome,
        decorative: Bool = true,
        accessibilityLabel: String? = nil
    ) {
        self.init(
            kind: GoatBrowserAppKind.resolve(raw),
            size: size,
            renderingMode: renderingMode,
            decorative: decorative,
            accessibilityLabel: accessibilityLabel
        )
    }

    public var resolvedAccessibilityLabel: String {
        explicitAccessibilityLabel ?? kind.displayName
    }

    public var body: some View {
        let base = GoatVectorAssetView(
            asset: kind.vectorAsset,
            size: size,
            renderingMode: renderingMode,
            palette: palette,
            colorScheme: colorScheme
        )
        if isDecorative {
            base.accessibilityHidden(true)
        } else {
            base
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(resolvedAccessibilityLabel)
                .accessibilityAddTraits(.isImage)
        }
    }
}

// MARK: - Verbatim Vector Catalog (Parsed Once)

private enum GoatBrowserAppVectorCatalog {
    private static let viewBox24 = CGRect(x: 0, y: 0, width: 24, height: 24)
    private static let stroke2Round = GoatVectorStrokeStyle(lineWidth: 2.0, lineCap: .round, lineJoin: .round)

    private static func tablerBrowser(_ paths: [String], brandHex: UInt32) -> GoatSVGVectorAsset {
        GoatSVGVectorAsset(
            viewBox: viewBox24,
            layers: paths.map { d in
                GoatVectorLayer(
                    d: d,
                    brandFill: .none,
                    stroke: stroke2Round,
                    brandStroke: .fixed(hex: brandHex)
                )
            }
        )
    }

    // Ground truth: apps/mobile/src/components/ui/SurfaceUseIcons.tsx (BrowserUseIcon)
    static let browser = GoatSVGVectorAsset(
        viewBox: viewBox24,
        layers: [
            GoatVectorLayer(
                parsedPath: GoatSVGPathParser.rect(x: 2.5, y: 3.25, width: 19, height: 17.5, rx: 3),
                fillOpacity: 0.09,
                brandFill: .monochromeInk,
                stroke: GoatVectorStrokeStyle(lineWidth: 1.75, lineCap: .butt, lineJoin: .round),
                brandStroke: .monochromeInk
            ),
            GoatVectorLayer(
                parsedPath: GoatSVGPathParser.line(x1: 2.5, y1: 8.25, x2: 21.5, y2: 8.25),
                brandFill: .none,
                stroke: GoatVectorStrokeStyle(lineWidth: 1.65, lineCap: .butt, lineJoin: .miter),
                brandStroke: .monochromeInk
            ),
            GoatVectorLayer(
                parsedPath: GoatSVGPathParser.circle(cx: 5.75, cy: 5.75, r: 0.85),
                brandFill: .monochromeInk
            ),
            GoatVectorLayer(
                parsedPath: GoatSVGPathParser.circle(cx: 8.35, cy: 5.75, r: 0.85),
                brandFill: .monochromeInk
            ),
            GoatVectorLayer(
                parsedPath: GoatSVGPathParser.line(x1: 11.25, y1: 5.75, x2: 18.25, y2: 5.75),
                brandFill: .none,
                stroke: GoatVectorStrokeStyle(lineWidth: 1.5, lineCap: .round, lineJoin: .miter),
                brandStroke: .monochromeInk
            ),
            GoatVectorLayer(
                parsedPath: GoatSVGPathParser.circle(cx: 12, cy: 14.4, r: 3.75),
                brandFill: .none,
                stroke: GoatVectorStrokeStyle(lineWidth: 1.45, lineCap: .butt, lineJoin: .miter),
                brandStroke: .monochromeInk
            ),
            GoatVectorLayer(
                parsedPath: GoatSVGPathParser.ellipse(cx: 12, cy: 14.4, rx: 1.65, ry: 3.75),
                brandFill: .none,
                stroke: GoatVectorStrokeStyle(lineWidth: 1.3, lineCap: .butt, lineJoin: .miter),
                brandStroke: .monochromeInk
            ),
            GoatVectorLayer(
                parsedPath: GoatSVGPathParser.line(x1: 8.35, y1: 14.4, x2: 15.65, y2: 14.4),
                brandFill: .none,
                stroke: GoatVectorStrokeStyle(lineWidth: 1.3, lineCap: .butt, lineJoin: .miter),
                brandStroke: .monochromeInk
            ),
        ]
    )

    // Ground truth: apps/mobile/src/components/ui/SurfaceUseIcons.tsx (ComputerUseIcon)
    static let computer = GoatSVGVectorAsset(
        viewBox: viewBox24,
        layers: [
            GoatVectorLayer(
                parsedPath: GoatSVGPathParser.rect(x: 2.25, y: 3.25, width: 19.5, height: 13.25, rx: 3),
                fillOpacity: 0.09,
                brandFill: .monochromeInk,
                stroke: GoatVectorStrokeStyle(lineWidth: 1.75, lineCap: .butt, lineJoin: .round),
                brandStroke: .monochromeInk
            ),
            GoatVectorLayer(
                d: "M10.1 16.5V18.35C10.1 19.35 9.2 20.15 8 20.25H16C14.8 20.15 13.9 19.35 13.9 18.35V16.5Z",
                brandFill: .monochromeInk
            ),
            GoatVectorLayer(
                parsedPath: GoatSVGPathParser.line(x1: 7.75, y1: 20.4, x2: 16.25, y2: 20.4),
                brandFill: .none,
                stroke: GoatVectorStrokeStyle(lineWidth: 1.75, lineCap: .round, lineJoin: .miter),
                brandStroke: .monochromeInk
            ),
            GoatVectorLayer(
                d: "M9.75 6.8L15.1 10.05C15.42 10.25 15.32 10.74 14.95 10.81L12.78 11.22L13.68 12.88C13.85 13.2 13.73 13.6 13.41 13.77C13.09 13.94 12.69 13.82 12.52 13.5L11.62 11.84L10.16 13.26C9.89 13.52 9.45 13.33 9.45 12.96V7.16C9.45 6.82 9.46 6.62 9.75 6.8Z",
                brandFill: .monochromeInk
            ),
        ]
    )

    // Ground truth: apps/mobile/src/components/ui/SurfaceUseIcons.tsx (PhoneUseIcon)
    static let phone = GoatSVGVectorAsset(
        viewBox: viewBox24,
        layers: [
            GoatVectorLayer(
                parsedPath: GoatSVGPathParser.rect(x: 5.75, y: 2.25, width: 12.5, height: 19.5, rx: 3),
                fillOpacity: 0.09,
                brandFill: .monochromeInk,
                stroke: GoatVectorStrokeStyle(lineWidth: 1.75, lineCap: .butt, lineJoin: .round),
                brandStroke: .monochromeInk
            ),
            GoatVectorLayer(
                parsedPath: GoatSVGPathParser.line(x1: 10.25, y1: 5.25, x2: 13.75, y2: 5.25),
                brandFill: .none,
                stroke: GoatVectorStrokeStyle(lineWidth: 1.5, lineCap: .round, lineJoin: .miter),
                brandStroke: .monochromeInk
            ),
            GoatVectorLayer(
                parsedPath: GoatSVGPathParser.circle(cx: 12, cy: 12, r: 3.1),
                brandFill: .none,
                stroke: GoatVectorStrokeStyle(lineWidth: 1.45, lineCap: .butt, lineJoin: .miter),
                brandStroke: .monochromeInk
            ),
            GoatVectorLayer(
                parsedPath: GoatSVGPathParser.circle(cx: 12, cy: 12, r: 1.35),
                brandFill: .monochromeInk
            ),
            GoatVectorLayer(
                parsedPath: GoatSVGPathParser.line(x1: 9.75, y1: 18.75, x2: 14.25, y2: 18.75),
                brandFill: .none,
                stroke: GoatVectorStrokeStyle(lineWidth: 1.5, lineCap: .round, lineJoin: .miter),
                brandStroke: .monochromeInk
            ),
        ]
    )

    // Ground truth: apps/web/src/browser/BrowserEnginePill.tsx (engine === "aside")
    static let aside = GoatSVGVectorAsset(
        viewBox: viewBox24,
        layers: [
            GoatVectorLayer(
                d: "M12 3L4 20h4l1.6-3.6h4.8L16 20h4L12 3zm-1 10.2L12 10.8l1 2.4h-2z",
                brandFill: .none,
                stroke: stroke2Round,
                brandStroke: .monochromeInk
            ),
        ]
    )

    // Ground truth: apps/web/src/browser/BrowserEnginePill.tsx (engine === "ego")
    static let ego = GoatSVGVectorAsset(
        viewBox: viewBox24,
        layers: [
            GoatVectorLayer(
                parsedPath: GoatSVGPathParser.circle(cx: 12, cy: 12, r: 9),
                brandFill: .none,
                stroke: stroke2Round,
                brandStroke: .monochromeInk
            ),
            GoatVectorLayer(
                d: "M9.5 8.5h5.5M9.5 12h4.5M9.5 15.5h5.5M9.5 8.5v7",
                brandFill: .none,
                stroke: stroke2Round,
                brandStroke: .monochromeInk
            ),
        ]
    )

    // Ground truth: @tabler/icons@3.44.0 icons/outline/brand-chrome.svg
    static let chrome = tablerBrowser(
        [
            "M3 12a9 9 0 1 0 18 0a9 9 0 1 0 -18 0",
            "M9 12a3 3 0 1 0 6 0a3 3 0 1 0 -6 0",
            "M12 9h8.4",
            "M14.598 13.5l-4.2 7.275",
            "M9.402 13.5l-4.2 -7.275",
        ],
        brandHex: 0x4285F4
    )

    // Ground truth: @tabler/icons@3.44.0 icons/outline/brand-safari.svg
    static let safari = tablerBrowser(
        [
            "M8 16l2 -6l6 -2l-2 6l-6 2",
            "M3 12a9 9 0 1 0 18 0a9 9 0 1 0 -18 0",
        ],
        brandHex: 0x0FB5EE
    )

    // Ground truth: @tabler/icons@3.44.0 icons/outline/brand-arc.svg
    static let arc = tablerBrowser(
        [
            "M4.687 14.694l-.987 2.103c-.502 1.07 -.125 2.387 .908 2.945c1.096 .59 2.444 .13 2.972 -.995l.9 -1.92",
            "M18.317 14.576c1.818 -1.6 3.16 -3.78 3.64 -6.217c.235 -1.194 -.525 -2.351 -1.695 -2.586a2.14 2.14 0 0 0 -1.625 .326c-.478 .323 -.81 .826 -.922 1.398c-.208 1.054 -.695 2.037 -1.366 2.872",
            "M12.68 12.759a5.4 5.4 0 0 1 -1.283 .157c-.336 0 -.683 -.04 -1.03 -.115c-1.44 -.31 -2.89 -1.215 -3.709 -2.315a3.7 3.7 0 0 1 -.487 -.853a2.157 2.157 0 0 0 -2.818 -1.213c-1.107 .455 -1.641 1.736 -1.196 2.86c.508 1.278 1.404 2.45 2.53 3.415a11.2 11.2 0 0 0 3.791 2.133c.953 .31 1.942 .483 2.916 .483a9.8 9.8 0 0 0 3.162 -.537",
            "M10.37 12.801l.943 -2.013c.09 -.19 .357 -.19 .446 0l.923 1.97h.006h-.006l1.88 4.015l.923 1.971a2.16 2.16 0 0 0 1.957 1.254q .29 0 .576 -.081c1.303 -.365 1.92 -1.887 1.339 -3.129l-1.04 -2.218l-1.968 -4.204l-.003 .003l.003 -.003l-2.862 -6.112a2.16 2.16 0 0 0 -1.954 -1.254c-.833 0 -1.593 .488 -1.953 1.254l-2.92 6.232",
        ],
        brandHex: 0x5A67F2
    )

    // Ground truth: @tabler/icons@3.44.0 icons/outline/brand-edge.svg
    static let edge = tablerBrowser(
        [
            "M20.978 11.372a9 9 0 1 0 -1.593 5.773",
            "M20.978 11.372c.21 2.993 -5.034 2.413 -6.913 1.486c1.392 -1.6 .402 -4.038 -2.274 -3.851c-1.745 .122 -2.927 1.157 -2.784 3.202c.28 3.99 4.444 6.205 10.36 4.79",
            "M3.022 12.628c-.283 -4.043 8.717 -7.228 11.248 -2.688",
            "M12.628 20.978c-2.993 .21 -5.162 -4.725 -3.567 -9.748",
        ],
        brandHex: 0x0078D7
    )

    // Ground truth: @tabler/icons@3.44.0 icons/outline/brand-firefox.svg
    static let firefox = tablerBrowser(
        [
            "M4.028 7.82a9 9 0 1 0 12.823 -3.4c-1.636 -1.02 -3.064 -1.02 -4.851 -1.02h-1.647",
            "M4.914 9.485c-1.756 -1.569 -.805 -5.38 .109 -6.17c.086 .896 .585 1.208 1.111 1.685c.88 -.275 1.313 -.282 1.867 0c.82 -.91 1.694 -2.354 2.628 -2.093c-1.082 1.741 -.07 3.733 1.371 4.173c-.17 .975 -1.484 1.913 -2.76 2.686c-1.296 .938 -.722 1.85 0 2.234c.949 .506 3.611 -1 4.545 .354c-1.698 .102 -1.536 3.107 -3.983 2.727c2.523 .957 4.345 .462 5.458 -.34c1.965 -1.52 2.879 -3.542 2.879 -5.557c-.014 -1.398 .194 -2.695 -1.26 -4.75",
        ],
        brandHex: 0xFF7139
    )

    // Ground truth: @tabler/icons@3.44.0 icons/outline/brand-opera.svg
    static let opera = tablerBrowser(
        [
            "M3 12a9 9 0 1 0 18 0a9 9 0 1 0 -18 0",
            "M9 12a3 5 0 1 0 6 0a3 5 0 1 0 -6 0",
        ],
        brandHex: 0xFF1B2D
    )

    // Ground truth: @tabler/icons@3.44.0 icons/outline/brand-vivaldi.svg
    static let vivaldi = tablerBrowser(
        [
            "M21.648 6.808c-2.468 4.28 -4.937 8.56 -7.408 12.836c-.397 .777 -1.366 1.301 -2.24 1.356c-.962 .102 -1.7 -.402 -2.154 -1.254c-1.563 -2.684 -3.106 -5.374 -4.66 -8.064c-.943 -1.633 -1.891 -3.266 -2.83 -4.905a2.47 2.47 0 0 1 -.06 -2.45a2.493 2.493 0 0 1 2.085 -1.307c.951 -.065 1.85 .438 2.287 1.281c.697 1.19 2.043 3.83 2.55 4.682a3.919 3.919 0 0 0 3.282 2.017c2.126 .133 3.974 -.95 4.21 -3.058c0 -.164 .228 -3.178 .846 -3.962c.619 -.784 1.64 -1.155 2.606 -.893a2.484 2.484 0 0 1 1.814 2.062c.08 .581 -.041 1.171 -.343 1.674",
        ],
        brandHex: 0xEF3939
    )

    static func asset(for kind: GoatBrowserAppKind) -> GoatSVGVectorAsset {
        switch kind {
        case .browser: return browser
        case .computer: return computer
        case .phone: return phone
        case .aside: return aside
        case .ego: return ego
        case .chrome: return chrome
        case .safari: return safari
        case .arc: return arc
        case .edge: return edge
        case .firefox: return firefox
        case .opera: return opera
        case .vivaldi: return vivaldi
        }
    }
}
