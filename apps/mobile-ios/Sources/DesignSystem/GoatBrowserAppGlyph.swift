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

    // Ground truth: packages/provider-icons/src/providerIconDefs.ts (asideIcon) & apps/web/src/browser/BrowserEnginePill.tsx (engine === "aside")
    static let aside = GoatSVGVectorAsset(
        viewBox: CGRect(x: 0, y: 0, width: 138, height: 138),
        layers: [
            GoatVectorLayer(
                d: "M130.068 36.9098C129.013 34.8966 127.853 32.9487 126.608 31.061C124.299 27.5618 121.678 24.2886 118.786 21.2713C118.465 20.9098 118.134 20.5534 117.792 20.212C117.441 19.8606 117.074 19.5192 116.703 19.1929C111.923 14.9808 105.552 12.8471 98.0464 12.8471C95.6115 12.8471 93.056 13.073 90.4001 13.5249C87.94 13.9416 85.3846 14.5591 82.7488 15.3724C71.5379 18.8314 59.835 25.6139 49.0558 34.8012C48.4182 35.3434 47.7856 35.8957 47.1531 36.4579C46.5255 37.0152 45.8979 37.5775 45.2804 38.1498C44.6779 37.5976 44.0654 37.0303 43.4378 36.4379C42.8404 35.8756 42.2329 35.2982 41.6104 34.7058C38.9394 32.1505 36.0426 29.2989 32.8897 26.1461L26.142 32.8885C29.3 36.0463 32.1516 38.938 34.7071 41.6139C35.2995 42.2314 35.8769 42.8388 36.4342 43.4363C37.0266 44.0638 37.5989 44.6763 38.1512 45.2787C37.5789 45.8962 37.0115 46.5238 36.4543 47.1513C35.8919 47.7839 35.3447 48.4165 34.8025 49.0541C25.6149 59.8328 18.8321 71.5403 15.3679 82.7508C14.5546 85.3764 13.9421 87.9318 13.5204 90.3918C12.9279 88.8706 12.4008 87.3143 11.9389 85.7329C11.4619 84.1214 11.0553 82.4797 10.7189 80.8129C9.94572 76.9975 9.53905 73.0464 9.53905 69C9.53905 56.1278 13.6459 44.2044 20.6194 34.4649C24.4451 29.1232 29.1242 24.4442 34.4661 20.6237C44.206 13.6454 56.1298 9.53871 68.9975 9.53871C73.0441 9.53871 76.9952 9.94536 80.8109 10.7185C80.9615 10.6683 81.1171 10.6181 81.2677 10.5729C84.2198 9.6592 87.1066 8.97643 89.9081 8.51455C92.7146 8.0577 95.4307 7.82676 98.0464 7.82676C99.0857 7.82676 100.11 7.8619 101.114 7.93721C91.5147 2.87165 80.5849 0 68.9975 0C30.9517 0 0 30.9556 0 69C0 80.582 2.86674 91.5013 7.93248 101.095C8.98679 103.103 10.1465 105.056 11.3916 106.939C13.7011 110.438 16.3218 113.711 19.2137 116.729C19.535 117.09 19.8663 117.447 20.2077 117.788C20.5642 118.144 20.9307 118.491 21.3123 118.822C26.0918 123.024 32.4579 125.153 39.9536 125.153C42.3885 125.153 44.939 124.927 47.5999 124.475C50.065 124.058 52.6204 123.441 55.2512 122.628C62.1695 120.489 69.2786 117.09 76.2371 112.637C80.5548 109.876 84.8173 106.713 88.9442 103.194C86.2582 100.734 83.8282 98.6353 81.6141 96.9032C72.1504 104.765 62.044 110.544 52.4347 113.516C47.9563 114.896 43.7843 115.584 40.064 115.584C38.8189 115.584 37.6291 115.509 36.4944 115.348C35.4652 115.218 34.4812 115.017 33.5474 114.751C32.8495 114.555 32.1818 114.324 31.5441 114.058C30.0731 113.445 28.7678 112.652 27.6432 111.683C27.1913 111.246 26.7495 110.81 26.3177 110.358C25.3438 109.233 24.5555 107.928 23.948 106.462C23.6769 105.824 23.446 105.152 23.2502 104.449C22.9841 103.515 22.7833 102.531 22.6477 101.502C22.0352 96.9735 22.6377 91.5364 24.4852 85.5622C27.4524 75.9532 33.2311 65.8472 41.0932 56.3838C41.6355 55.7312 42.1877 55.0835 42.75 54.4359C43.3023 53.7933 43.8696 53.1607 44.442 52.5282C45.7122 51.1275 47.0275 49.7519 48.3881 48.3914C49.7487 47.0308 51.1243 45.7155 52.5251 44.4454C53.1576 43.873 53.7952 43.3057 54.4379 42.7535C55.0855 42.1862 55.7332 41.6339 56.3859 41.0917C65.8496 33.2349 75.956 27.4564 85.5653 24.4844C90.0437 23.1038 94.2157 22.416 97.936 22.416C99.1811 22.416 100.371 22.4913 101.506 22.6519C102.54 22.7824 103.524 22.9833 104.458 23.2493C105.156 23.4451 105.818 23.6761 106.456 23.9422C107.922 24.5496 109.227 25.3428 110.352 26.3118C110.804 26.7485 111.245 27.1903 111.682 27.6422C112.651 28.7617 113.444 30.067 114.047 31.5279C114.323 32.1705 114.554 32.8433 114.75 33.5461C115.016 34.4799 115.217 35.4639 115.352 36.4931C115.965 41.0215 115.362 46.4585 113.515 52.4328C110.548 62.0418 104.769 72.1528 96.9068 81.6162C96.3645 82.2688 95.8123 82.9165 95.25 83.5591C94.6977 84.2017 94.1304 84.8343 93.553 85.4668C93.0008 84.784 92.4836 84.1113 91.9916 83.4587C91.4544 82.7458 90.9574 82.0479 90.4905 81.3702C87.2422 76.636 85.7009 72.7201 85.7009 69C85.7009 60.7967 93.1865 51.6747 109.905 34.8464C109.398 33.0692 108.59 31.5982 107.495 30.5038C106.3 29.3089 104.759 28.5559 103.152 28.099C86.3234 44.8169 77.2061 52.3022 69.0025 52.3022C65.2773 52.3022 61.3662 50.761 56.6319 47.5128C55.0454 48.9235 53.479 50.4045 51.9427 51.9408C50.4064 53.477 48.9253 55.0434 47.5095 56.6348C50.7578 61.364 52.2991 65.2799 52.2991 69C52.2991 77.2033 44.8135 86.3253 28.095 103.149C28.6021 104.926 29.4054 106.397 30.5049 107.496C31.7048 108.691 33.2411 109.444 34.8477 109.901C51.6766 93.1831 60.7939 85.6978 69.0025 85.6978C72.7227 85.6978 76.6338 87.239 81.3681 90.4872C82.0459 90.9491 82.7438 91.4511 83.4617 91.9883C84.1144 92.4803 84.7871 93.0024 85.475 93.5546C87.694 95.3319 90.0939 97.4203 92.7196 99.8452C93.3221 100.397 93.9396 100.97 94.5672 101.562C95.1646 102.124 95.7721 102.702 96.3896 103.294C99.0656 105.85 101.957 108.696 105.11 111.854L111.858 105.107C108.705 101.954 105.853 99.062 103.298 96.3861C102.705 95.7686 102.128 95.1612 101.566 94.5637C100.978 93.9362 100.401 93.3187 99.8488 92.7162C100.421 92.0937 100.988 91.4762 101.541 90.8487C102.103 90.2161 102.655 89.5785 103.203 88.9409C112.39 78.1622 119.168 66.4547 122.632 55.2492C123.445 52.6185 124.058 50.0632 124.475 47.5981C125.067 49.1243 125.599 50.6807 126.061 52.2671C126.538 53.8786 126.945 55.5203 127.281 57.1871C128.054 61.0025 128.461 64.9536 128.461 69C128.461 81.8672 124.354 93.7906 117.381 103.53C113.56 108.872 108.876 113.556 103.534 117.376C93.794 124.355 81.8702 128.461 68.9975 128.461C64.9559 128.461 61.0048 128.055 57.1891 127.281C57.0385 127.332 56.8829 127.382 56.7323 127.427C50.8281 129.249 45.185 130.173 39.9536 130.173C38.9143 130.173 37.8901 130.138 36.886 130.063C46.4853 135.128 57.41 138 68.9975 138C107.048 138 138 107.044 138 69C138 57.423 135.133 46.5037 130.068 36.9098Z",
                brandFill: .monochromeInk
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
