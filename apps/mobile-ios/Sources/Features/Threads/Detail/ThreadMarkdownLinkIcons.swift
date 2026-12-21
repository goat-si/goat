import CoreGraphics
import Foundation
import ImageIO
import SwiftUI
#if canImport(UIKit)
import UIKit
typealias ThreadMarkdownPlatformImage = UIImage
#elseif canImport(AppKit)
import AppKit
typealias ThreadMarkdownPlatformImage = NSImage
#endif

/// Source-control forge icons bundled under `Resources/LinkIcons/` (1:1 with RN `apps/mobile/assets/link-icons/`).
public enum ThreadMarkdownSourceControlIconKind: String, CaseIterable, Sendable, Hashable {
    case github = "github"
    case gitlab = "gitlab"
    case bitbucket = "bitbucket"
    case azureDevOps = "azure-devops"
    case gitcafe = "gitcafe"
    case forgejo = "forgejo"
    case cursorOrigin = "cursor-origin"

    public var resourceName: String { rawValue }

    /// Matches `isMonochromeSourceControlIcon` (`packages/goat2-client/src/forge-definitions/definition.ts`):
    /// marks drawn solely in `currentColor` tint to the link's foreground color; branded multi-color logos keep their own colors.
    public var tintsToLinkColor: Bool {
        switch self {
        case .github, .cursorOrigin:
            return true
        case .gitlab, .bitbucket, .azureDevOps, .gitcafe, .forgejo:
            return false
        }
    }
}

/// Resolved source-control host icon metadata.
public struct ThreadMarkdownSourceControlLinkIcon: Equatable, Hashable, Sendable {
    public let kind: ThreadMarkdownSourceControlIconKind

    public init(kind: ThreadMarkdownSourceControlIconKind) {
        self.kind = kind
    }

    public var resourceName: String { kind.resourceName }
    public var tints: Bool { kind.tintsToLinkColor }
}

/// File icons bundled under `Resources/FileIcons/pierre_*.png` (1:1 with RN `apps/mobile/assets/file-icons/`).
public enum ThreadMarkdownFileIconKind: String, CaseIterable, Sendable, Hashable {
    case agents
    case astro
    case babel
    case bash
    case biome
    case bootstrap
    case browserslist
    case bun
    case c
    case claude
    case cpp
    case css
    case database
    case `default`
    case docker
    case eslint
    case font
    case git
    case go
    case graphql
    case html
    case image
    case javascript
    case json
    case markdown
    case mcp
    case nextjs
    case npm
    case oxc
    case pnpm
    case postcss
    case prettier
    case python
    case react
    case ruby
    case rust
    case sass
    case stylelint
    case svelte
    case svg
    case svgo
    case swift
    case table
    case tailwind
    case terraform
    case text
    case typescript
    case video
    case vite
    case vscode
    case vue
    case wasm
    case webpack
    case yml
    case zig
    case zip

    public var resourceName: String { "pierre_\(rawValue)" }
}

/// Resolves RN-parity inline link/file icons and caches scaled/tinted platform images in memory for 120Hz scrolling.
public enum ThreadMarkdownLinkIcons {
    public static let linkIconsSubdirectory = "LinkIcons"
    public static let fileIconsSubdirectory = "FileIcons"
    private static let defaultRenderScale: CGFloat = 3.0

    // MARK: - Source-Control Host Matching (1:1 with sourceControlClients + forge-definitions)

    public static func resolveLinkIcon(for url: URL) -> ThreadMarkdownSourceControlLinkIcon? {
        guard let host = url.host else { return nil }
        return resolveLinkIcon(forHost: host)
    }

    public static func resolveLinkIcon(forHost rawHost: String) -> ThreadMarkdownSourceControlLinkIcon? {
        var host = rawHost.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        while host.hasSuffix(".") {
            host.removeLast()
        }
        guard !host.isEmpty else { return nil }

        if matchesDomain(host, publicHost: "github.com") {
            return ThreadMarkdownSourceControlLinkIcon(kind: .github)
        }
        if matchesDomain(host, publicHost: "gitlab.com") {
            return ThreadMarkdownSourceControlLinkIcon(kind: .gitlab)
        }
        if matchesDomain(host, publicHost: "bitbucket.org") {
            return ThreadMarkdownSourceControlLinkIcon(kind: .bitbucket)
        }
        if matchesDomain(host, publicHost: "git.cafe") {
            return ThreadMarkdownSourceControlLinkIcon(kind: .gitcafe)
        }
        if matchesDomain(host, publicHost: "codeberg.org") {
            return ThreadMarkdownSourceControlLinkIcon(kind: .forgejo)
        }
        if matchesDomain(host, publicHost: "origin.cursor.com") || matchesDomain(host, publicHost: "cursor.com") {
            return ThreadMarkdownSourceControlLinkIcon(kind: .cursorOrigin)
        }
        if matchesDomain(host, publicHost: "dev.azure.com")
            || (host.hasSuffix(".visualstudio.com") && host.count > ".visualstudio.com".count)
        {
            return ThreadMarkdownSourceControlLinkIcon(kind: .azureDevOps)
        }
        let labels = host.split(separator: ".")
        if labels.contains("forgejo") || labels.contains("gitea") {
            return ThreadMarkdownSourceControlLinkIcon(kind: .forgejo)
        }
        return nil
    }

    private static func matchesDomain(_ host: String, publicHost: String) -> Bool {
        host == publicHost || host.hasSuffix(".\(publicHost)")
    }

    // MARK: - File Icon Matching (1:1 with apps/mobile/src/lib/markdownLinks.ts)

    private static let videoExtensions: Set<String> = [
        "avi", "m4v", "mkv", "mov", "mp4", "ogv", "webm",
    ]

    private static let positionSuffixRegex = try? NSRegularExpression(
        pattern: #"(?::\d+(?::\d+|-\d+)?|#L\d+(?:C\d+|-L?\d+)?)$"#,
        options: .caseInsensitive
    )

    private static let fileIconByName: [String: ThreadMarkdownFileIconKind] = [
        ".babelrc": .babel,
        ".babelrc.json": .babel,
        ".bash_profile": .bash,
        ".bashrc": .bash,
        ".browserslistrc": .browserslist,
        ".dockerignore": .docker,
        ".eslintignore": .eslint,
        ".eslintrc": .eslint,
        ".eslintrc.cjs": .eslint,
        ".eslintrc.js": .eslint,
        ".eslintrc.json": .eslint,
        ".eslintrc.yaml": .eslint,
        ".eslintrc.yml": .eslint,
        ".gitattributes": .git,
        ".gitignore": .git,
        ".gitkeep": .git,
        ".gitmodules": .git,
        ".oxlintrc.json": .oxc,
        ".postcssrc": .postcss,
        ".postcssrc.json": .postcss,
        ".postcssrc.yaml": .postcss,
        ".postcssrc.yml": .postcss,
        ".prettierignore": .prettier,
        ".prettierrc": .prettier,
        ".prettierrc.json": .prettier,
        ".prettierrc.cjs": .prettier,
        ".prettierrc.js": .prettier,
        ".prettierrc.mjs": .prettier,
        ".prettierrc.toml": .prettier,
        ".prettierrc.yaml": .prettier,
        ".prettierrc.yml": .prettier,
        ".stylelintignore": .stylelint,
        ".stylelintrc": .stylelint,
        ".stylelintrc.cjs": .stylelint,
        ".stylelintrc.js": .stylelint,
        ".stylelintrc.json": .stylelint,
        ".stylelintrc.mjs": .stylelint,
        ".stylelintrc.yaml": .stylelint,
        ".stylelintrc.yml": .stylelint,
        ".terraform.lock.hcl": .terraform,
        ".zprofile": .bash,
        ".zshenv": .bash,
        ".zshrc": .bash,
        "agents.md": .agents,
        "babel.config.js": .babel,
        "babel.config.cjs": .babel,
        "babel.config.json": .babel,
        "babel.config.mjs": .babel,
        "biome.json": .biome,
        "biome.jsonc": .biome,
        "bun.lock": .bun,
        "bun.lockb": .bun,
        "bunfig.toml": .bun,
        "claude.md": .claude,
        "compose.yaml": .docker,
        "compose.yml": .docker,
        "docker-compose.yaml": .docker,
        "docker-compose.yml": .docker,
        "docker-compose.override.yml": .docker,
        "dockerfile": .docker,
        "eslint.config.js": .eslint,
        "eslint.config.cjs": .eslint,
        "eslint.config.mjs": .eslint,
        "eslint.config.mts": .eslint,
        "eslint.config.ts": .eslint,
        "gemfile": .ruby,
        "next.config.js": .nextjs,
        "next.config.mjs": .nextjs,
        "next.config.mts": .nextjs,
        "next.config.ts": .nextjs,
        "package.json": .npm,
        "pnpm-lock.yaml": .pnpm,
        "pnpm-workspace.yaml": .pnpm,
        "postcss.config.js": .postcss,
        "postcss.config.cjs": .postcss,
        "postcss.config.mjs": .postcss,
        "postcss.config.ts": .postcss,
        "prettier.config.js": .prettier,
        "prettier.config.cjs": .prettier,
        "prettier.config.mjs": .prettier,
        "rakefile": .ruby,
        "readme.md": .markdown,
        "stylelint.config.js": .stylelint,
        "stylelint.config.cjs": .stylelint,
        "stylelint.config.mjs": .stylelint,
        "svgo.config.js": .svgo,
        "svgo.config.cjs": .svgo,
        "svgo.config.mjs": .svgo,
        "svgo.config.ts": .svgo,
        "tailwind.config.js": .tailwind,
        "tailwind.config.cjs": .tailwind,
        "tailwind.config.mjs": .tailwind,
        "tailwind.config.ts": .tailwind,
        "tsconfig.json": .typescript,
        "vite.config.js": .vite,
        "vite.config.mjs": .vite,
        "vite.config.mts": .vite,
        "vite.config.ts": .vite,
        "webpack.config.js": .webpack,
        "webpack.config.babel.js": .webpack,
        "webpack.config.cjs": .webpack,
        "webpack.config.mjs": .webpack,
        "webpack.config.ts": .webpack,
    ]

    private static let fileIconByExtension: [String: ThreadMarkdownFileIconKind] = [
        "7z": .zip,
        "astro": .astro,
        "avif": .image,
        "code-workspace": .vscode,
        "bash": .bash,
        "bmp": .image,
        "bz2": .zip,
        "c": .c,
        "cc": .cpp,
        "cjs": .javascript,
        "cpp": .cpp,
        "cxx": .cpp,
        "css": .css,
        "csv": .table,
        "cts": .typescript,
        "db": .database,
        "env": .text,
        "env.development": .text,
        "env.local": .text,
        "env.production": .text,
        "eot": .font,
        "erb": .ruby,
        "fish": .bash,
        "gif": .image,
        "go": .go,
        "gql": .graphql,
        "graphql": .graphql,
        "gz": .zip,
        "h": .c,
        "hh": .cpp,
        "hpp": .cpp,
        "hxx": .cpp,
        "htm": .html,
        "html": .html,
        "ico": .image,
        "icns": .image,
        "ini": .text,
        "inl": .cpp,
        "jar": .zip,
        "jpeg": .image,
        "jpg": .image,
        "js": .javascript,
        "jsx": .react,
        "json": .json,
        "jsonc": .json,
        "less": .css,
        "md": .markdown,
        "mdx": .markdown,
        "mdx.tsx": .markdown,
        "mjs": .javascript,
        "mts": .typescript,
        "png": .image,
        "postcss": .css,
        "py": .python,
        "pyi": .python,
        "pyw": .python,
        "pyx": .python,
        "rake": .ruby,
        "rar": .zip,
        "rb": .ruby,
        "rs": .rust,
        "sass": .sass,
        "scss": .sass,
        "sh": .bash,
        "sql": .database,
        "sqlite": .database,
        "sqlite3": .database,
        "svelte": .svelte,
        "svg": .svg,
        "swift": .swift,
        "tar": .zip,
        "tf": .terraform,
        "tfstate": .terraform,
        "tfvars": .terraform,
        "tgz": .zip,
        "ts": .typescript,
        "tsv": .table,
        "tsx": .react,
        "txt": .text,
        "woff": .font,
        "woff2": .font,
        "vue": .vue,
        "wasm": .wasm,
        "webp": .image,
        "yml": .yml,
        "yaml": .yml,
        "zig": .zig,
        "zip": .zip,
        "zsh": .bash,
    ]

    public static func resolveFileIcon(for value: String) -> ThreadMarkdownFileIconKind {
        let basename = extractNormalizedBasename(from: value)
        guard !basename.isEmpty else { return .default }

        if let dotIndex = basename.lastIndex(of: ".") {
            let ext = String(basename[basename.index(after: dotIndex)...])
            if videoExtensions.contains(ext) {
                return .video
            }
        }

        if let exact = fileIconByName[basename] {
            return exact
        }
        if basename.hasPrefix("tsconfig.") && basename.hasSuffix(".json") {
            return .typescript
        }

        let segments = basename.split(separator: ".", omittingEmptySubsequences: false)
        if segments.count > 1 {
            for index in 1..<segments.count {
                let candidate = segments[index...].joined(separator: ".")
                if let matched = fileIconByExtension[candidate] {
                    return matched
                }
            }
        }
        return .default
    }

    private static func extractNormalizedBasename(from value: String) -> String {
        var normalized = value.replacingOccurrences(of: "\\", with: "/")
        while normalized.hasSuffix("/") && normalized.count > 1 {
            normalized.removeLast()
        }
        var name = normalized.split(separator: "/").last.map(String.init) ?? normalized
        if let regex = positionSuffixRegex,
           let match = regex.firstMatch(in: name, range: NSRange(name.startIndex..., in: name)),
           let range = Range(match.range, in: name)
        {
            name = String(name[..<range.lowerBound])
        }
        return name.lowercased()
    }

    /// Mention/file chip foreground hex color meeting >= 5:1 WCAG contrast on both Light and Dark surfaces,
    /// matching RN `CONTEXT_CHIP_PRESENTATIONS.mention` (`#0096af` contrast-adjusted per theme).
    public static func fileChipHexColor(for palette: GoatColorPalette) -> GoatHexColor {
        ThreadRNFeedStyle.isDark(palette)
            ? GoatHexColor(hex: 0x4AD3E8)
            : GoatHexColor(hex: 0x006B7D)
    }

    /// Preserves authored markdown link labels while compacting raw `file://` URIs or empty labels to RN's
    /// `basename · L<line>` format.
    public static func fileDisplayLabel(authoredLabel: String, path: String, line: Int?) -> String {
        let trimmed = authoredLabel.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty, !trimmed.lowercased().hasPrefix("file://") {
            return authoredLabel
        }
        var normalized = path.replacingOccurrences(of: "\\", with: "/")
        while normalized.hasSuffix("/") && normalized.count > 1 {
            normalized.removeLast()
        }
        let base = normalized.split(separator: "/").last.map(String.init) ?? normalized
        let composed: String
        if let line, line > 0 {
            composed = "\(base) · L\(line)"
        } else {
            composed = base
        }
        return composed.precomposedStringWithCanonicalMapping
    }

    // MARK: - Bundle Lookup & Bounded 120Hz Memory Cache

    public static func resourceURL(subdirectory: String, resourceName: String) -> URL? {
        for bundle in [Bundle.module, Bundle.main] {
            if let url = bundle.url(forResource: resourceName, withExtension: "png", subdirectory: subdirectory) {
                return url
            }
            if let url = bundle.url(forResource: resourceName, withExtension: "png") {
                return url
            }
        }
        return nil
    }

    private struct RenderedCacheKey: Hashable {
        let subdirectory: String
        let resourceName: String
        let tintRGB: UInt32?
        let pointSizeQuarter: Int
        let scaleTenths: Int
    }

    private final class IconCacheStore: @unchecked Sendable {
        private let lock = NSLock()
        private let rawCapacity = 64
        private let renderedCapacity = 256
        private var rawImages: [String: CGImage] = [:]
        private var renderedImages: [RenderedCacheKey: (image: ThreadMarkdownPlatformImage, stamp: UInt64)] = [:]
        private var clock: UInt64 = 0
        private var hits = 0
        private var misses = 0
        private var observerTokens: [CacheNotificationToken] = []

        init() {
            let trimToken = NotificationCenter.default.addObserver(
                forName: .goatVolatileCachesShouldTrim,
                object: nil,
                queue: nil
            ) { [weak self] _ in
                self?.trimMemory()
            }
            observerTokens.append(CacheNotificationToken(trimToken))
            #if canImport(UIKit)
            let memToken = NotificationCenter.default.addObserver(
                forName: UIApplication.didReceiveMemoryWarningNotification,
                object: nil,
                queue: nil
            ) { [weak self] _ in
                self?.trimMemory()
            }
            observerTokens.append(CacheNotificationToken(memToken))
            #endif
        }

        func image(
            subdirectory: String,
            resourceName: String,
            tintHex: GoatHexColor?,
            pointSize: CGFloat,
            scale: CGFloat
        ) -> ThreadMarkdownPlatformImage? {
            let clampedPointSize = max(8, min(64, pointSize))
            let clampedScale = max(1, min(4, scale))
            let tintRGB: UInt32? = tintHex.map {
                (UInt32($0.red) << 16) | (UInt32($0.green) << 8) | UInt32($0.blue)
            }
            let key = RenderedCacheKey(
                subdirectory: subdirectory,
                resourceName: resourceName,
                tintRGB: tintRGB,
                pointSizeQuarter: Int((clampedPointSize * 4).rounded()),
                scaleTenths: Int((clampedScale * 10).rounded())
            )

            let cached: ThreadMarkdownPlatformImage? = lock.withLock {
                if let entry = renderedImages[key] {
                    hits += 1
                    clock &+= 1
                    renderedImages[key] = (image: entry.image, stamp: clock)
                    return entry.image
                }
                misses += 1
                return nil
            }
            if let cached { return cached }

            guard let sourceCGImage = loadRawCGImage(subdirectory: subdirectory, resourceName: resourceName) else {
                return nil
            }
            guard let rendered = renderPlatformImage(
                from: sourceCGImage,
                tintHex: tintHex,
                pointSize: clampedPointSize,
                scale: clampedScale
            ) else {
                return nil
            }

            lock.withLock {
                clock &+= 1
                renderedImages[key] = (image: rendered, stamp: clock)
                if renderedImages.count > renderedCapacity,
                   let evicted = renderedImages.min(by: { $0.value.stamp < $1.value.stamp })?.key
                {
                    renderedImages.removeValue(forKey: evicted)
                }
            }
            return rendered
        }

        private func loadRawCGImage(subdirectory: String, resourceName: String) -> CGImage? {
            let rawKey = "\(subdirectory)/\(resourceName)"
            if let existing = lock.withLock({ rawImages[rawKey] }) {
                return existing
            }
            guard let url = ThreadMarkdownLinkIcons.resourceURL(
                subdirectory: subdirectory,
                resourceName: resourceName
            ),
                let source = CGImageSourceCreateWithURL(url as CFURL, nil),
                let cgImage = CGImageSourceCreateImageAtIndex(source, 0, nil)
            else {
                return nil
            }
            lock.withLock {
                if rawImages.count >= rawCapacity {
                    rawImages.removeAll(keepingCapacity: true)
                }
                rawImages[rawKey] = cgImage
            }
            return cgImage
        }

        func stats() -> (rawCount: Int, renderedCount: Int, hits: Int, misses: Int) {
            lock.withLock {
                (rawImages.count, renderedImages.count, hits, misses)
            }
        }

        func trimMemory() {
            lock.withLock {
                renderedImages.removeAll()
                rawImages.removeAll()
            }
        }

        func resetForTesting() {
            lock.withLock {
                renderedImages.removeAll()
                rawImages.removeAll()
                clock = 0
                hits = 0
                misses = 0
            }
        }
    }

    private static let cacheStore = IconCacheStore()

    static func platformImage(
        for linkIcon: ThreadMarkdownSourceControlLinkIcon,
        tintHex: GoatHexColor,
        pointSize: CGFloat,
        scale: CGFloat = defaultRenderScale
    ) -> ThreadMarkdownPlatformImage? {
        cacheStore.image(
            subdirectory: linkIconsSubdirectory,
            resourceName: linkIcon.resourceName,
            tintHex: linkIcon.tints ? tintHex : nil,
            pointSize: pointSize,
            scale: scale
        )
    }

    static func platformImage(
        for fileIcon: ThreadMarkdownFileIconKind,
        pointSize: CGFloat,
        scale: CGFloat = defaultRenderScale
    ) -> ThreadMarkdownPlatformImage? {
        cacheStore.image(
            subdirectory: fileIconsSubdirectory,
            resourceName: fileIcon.resourceName,
            tintHex: nil,
            pointSize: pointSize,
            scale: scale
        )
    }

    public static func trimMemory() {
        cacheStore.trimMemory()
    }

    internal static func cacheStats() -> (rawCount: Int, renderedCount: Int, hits: Int, misses: Int) {
        cacheStore.stats()
    }

    internal static func resetCacheForTesting() {
        cacheStore.resetForTesting()
    }

    private static func renderPlatformImage(
        from source: CGImage,
        tintHex: GoatHexColor?,
        pointSize: CGFloat,
        scale: CGFloat
    ) -> ThreadMarkdownPlatformImage? {
        let pixelDim = max(1, Int((pointSize * scale).rounded()))
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        let bitmapInfo = CGImageAlphaInfo.premultipliedLast.rawValue
        guard let ctx = CGContext(
            data: nil,
            width: pixelDim,
            height: pixelDim,
            bitsPerComponent: 8,
            bytesPerRow: 0,
            space: colorSpace,
            bitmapInfo: bitmapInfo
        ) else {
            return nil
        }

        let rect = CGRect(x: 0, y: 0, width: pixelDim, height: pixelDim)
        ctx.interpolationQuality = .high
        ctx.clear(rect)

        ctx.draw(source, in: rect)
        if let tintHex {
            ctx.setBlendMode(.sourceIn)
            ctx.setFillColor(
                red: CGFloat(tintHex.red) / 255.0,
                green: CGFloat(tintHex.green) / 255.0,
                blue: CGFloat(tintHex.blue) / 255.0,
                alpha: 1.0
            )
            ctx.fill(rect)
        }

        guard let outputCGImage = ctx.makeImage() else { return nil }
        #if canImport(UIKit)
        return UIImage(cgImage: outputCGImage, scale: scale, orientation: .up)
            .withRenderingMode(.alwaysOriginal)
        #elseif canImport(AppKit)
        return NSImage(cgImage: outputCGImage, size: NSSize(width: pointSize, height: pointSize))
        #endif
    }
}
