import Foundation
import SwiftUI

/// Crop framing for custom bot avatar images (`crates/goat2-contracts/src/bot.rs:149`, RN `GoatBotFace.tsx:312-317`).
public enum BotAvatarCropMode: String, Sendable, Equatable, Hashable {
    case circle
    case rounded
    case square

    public init(raw: String?) {
        switch raw?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "square": self = .square
        case "rounded": self = .rounded
        default: self = .circle
        }
    }

    public func cornerRadius(for size: CGFloat) -> CGFloat {
        switch self {
        case .square: return max(2, round(size * 0.08))
        case .rounded: return max(4, round(size * 0.24))
        case .circle: return size / 2
        }
    }
}

/// Pure non-image fallback face resolution (also used while custom avatar image bytes are loading or on failure).
public enum BotFaceFallback: Sendable, Equatable {
    case goatMark
    case preset(preset: BotFacePreset, colorHex: String)
    case emoji(text: String, colorHex: String)
}

/// Deterministic face presentation resolved from `BotProfile.face`, `botID`, and `isMain`
/// (1:1 with RN `GoatBotFace.tsx` & `packages/bot-face/src/shapes.ts`).
public enum BotFaceResolvedPresentation: Sendable, Equatable {
    case image(path: String, crop: BotAvatarCropMode, fallback: BotFaceFallback)
    case goatMark
    case preset(preset: BotFacePreset, colorHex: String)
    case emoji(text: String, colorHex: String)

    public static func resolve(
        face: BotFaceDescriptor?,
        botID: String,
        isMain: Bool
    ) -> BotFaceResolvedPresentation {
        let fallback = resolveFallback(face: face, botID: botID, isMain: isMain)
        if let rawURL = face?.imageURL?.trimmingCharacters(in: .whitespacesAndNewlines),
           isSafeAvatarSource(rawURL) {
            return .image(path: rawURL, crop: BotAvatarCropMode(raw: face?.imageCrop), fallback: fallback)
        }
        switch fallback {
        case .goatMark: return .goatMark
        case .preset(let preset, let colorHex): return .preset(preset: preset, colorHex: colorHex)
        case .emoji(let text, let colorHex): return .emoji(text: text, colorHex: colorHex)
        }
    }

    public static func resolveFallback(
        face: BotFaceDescriptor?,
        botID: String,
        isMain: Bool
    ) -> BotFaceFallback {
        let canonicalID = HostScopedThreadID.rawThreadID(from: botID)
        let colorHex = resolveColorHex(face?.color, botID: canonicalID)
        if let face {
            if isMain && face.isGoat {
                return .goatMark
            }
            if let preset = resolvePreset(face.shape) {
                return .preset(preset: preset, colorHex: colorHex)
            }
            let trimmed = face.shape.trimmingCharacters(in: .whitespacesAndNewlines)
            let lower = trimmed.lowercased()
            if !trimmed.isEmpty, lower != "classic", lower != "goat" {
                return .emoji(text: trimmed, colorHex: colorHex)
            }
        }
        if !isMain {
            let derived = BotFacePresets.face(from: canonicalID)
            let shapeIndex = max(0, min(derived.shapeIndex, BotFacePresets.shapes.count - 1))
            let effectiveColor = resolveExplicitColorHex(face?.color) ?? derived.colorHex
            return .preset(preset: BotFacePresets.shapes[shapeIndex], colorHex: effectiveColor)
        }
        return .goatMark
    }

    public static func resolvePreset(_ rawShape: String?) -> BotFacePreset? {
        guard let rawShape else { return nil }
        let lower = rawShape.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !lower.isEmpty else { return nil }
        let canonical: String
        switch lower {
        case "circle": canonical = "round"
        case "square": canonical = "squircle"
        default: canonical = lower
        }
        return BotFacePresets.shapes.first(where: { $0.id == canonical })
    }

    public static func resolveColorHex(_ rawColor: String?, botID: String) -> String {
        resolveExplicitColorHex(rawColor) ?? BotFacePresets.face(from: botID).colorHex
    }

    private static func resolveExplicitColorHex(_ rawColor: String?) -> String? {
        guard let rawColor else { return nil }
        let trimmed = rawColor.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        if isHexColor(trimmed) {
            return trimmed
        }
        let lower = trimmed.lowercased()
        if let named = BotFacePresets.colors.first(where: { $0.id == lower }) {
            return named.hex
        }
        return nil
    }

    private static func isHexColor(_ raw: String) -> Bool {
        let digits = raw.hasPrefix("#") ? String(raw.dropFirst()) : raw
        guard digits.count == 6 || digits.count == 3 else { return false }
        return digits.unicodeScalars.allSatisfy {
            ($0.value >= 0x30 && $0.value <= 0x39)
                || ($0.value >= 0x41 && $0.value <= 0x46)
                || ($0.value >= 0x61 && $0.value <= 0x66)
        }
    }

    static func isSafeAvatarSource(_ raw: String) -> Bool {
        guard !raw.isEmpty else { return false }
        if raw.hasPrefix("/api/bots/avatars/") || raw.hasPrefix("/api/media-gen/file/") {
            let lower = raw.lowercased()
            return !raw.contains("..") && !raw.contains("\\") && !raw.contains("://")
                && !raw.contains("#") && !raw.contains("//")
                && !lower.contains("%2e") && !lower.contains("%2f") && !lower.contains("%5c")
        }
        return raw.hasPrefix("file://") || raw.hasPrefix("data:image/")
    }
}

/// Bounded, deduplicated in-memory cache for custom bot avatar bytes loaded over Pen HTTP.
public actor BotAvatarImageCache {
    public static let shared = BotAvatarImageCache()

    private let maxEntries: Int
    private var dataByKey: [String: Data] = [:]
    private var insertionOrder: [String] = []
    private var inFlight: [String: Task<Data?, Never>] = [:]

    public init(maxEntries: Int = 128) {
        self.maxEntries = max(1, maxEntries)
    }

    public func cachedData(environmentID: String, path: String) -> Data? {
        dataByKey[Self.cacheKey(environmentID: environmentID, path: path)]
    }

    public func load(
        environmentID: String,
        path: String,
        fetcher: @escaping @Sendable (String, String) async throws -> Data
    ) async -> Data? {
        let key = Self.cacheKey(environmentID: environmentID, path: path)
        if let cached = dataByKey[key] {
            return cached
        }
        if let existing = inFlight[key] {
            return await existing.value
        }
        let task = Task<Data?, Never> {
            if path.hasPrefix("file://"), let url = URL(string: path) {
                return try? Data(contentsOf: url)
            }
            if path.hasPrefix("data:image/"), let comma = path.firstIndex(of: ",") {
                let encoded = String(path[path.index(after: comma)...])
                return Data(base64Encoded: encoded)
            }
            return try? await fetcher(environmentID, path)
        }
        inFlight[key] = task
        let result = await task.value
        inFlight.removeValue(forKey: key)
        if let data = result, !data.isEmpty {
            store(data, forKey: key)
            return data
        }
        return nil
    }

    public func clear() {
        dataByKey.removeAll()
        insertionOrder.removeAll()
        for task in inFlight.values { task.cancel() }
        inFlight.removeAll()
    }

    private func store(_ data: Data, forKey key: String) {
        if dataByKey[key] == nil {
            insertionOrder.append(key)
        }
        dataByKey[key] = data
        while insertionOrder.count > maxEntries {
            let evicted = insertionOrder.removeFirst()
            dataByKey.removeValue(forKey: evicted)
        }
    }

    private static func cacheKey(environmentID: String, path: String) -> String {
        "\(environmentID)|\(path)"
    }
}

public typealias BotAvatarImageLoader = @Sendable (String, String) async throws -> Data

/// Unified bot face renderer shared across BotsTab hero, BotsTab roster rows, Bot Chat header,
/// and proactive bot update rows (1:1 parity with RN `GoatBotFaceAvatar`).
public struct BotFaceAvatarView: View {
    @Environment(\.goatPalette) private var palette
    public let face: BotFaceDescriptor?
    public let botID: String
    public let isMain: Bool
    public let machineID: String?
    public let size: CGFloat
    public let eyeColor: Color?
    public let loadAvatar: BotAvatarImageLoader?

    @State private var loadedImage: GoatCachedImage?
    @State private var loadedKey: String?
    @State private var isLoadingImage = false
    @State private var retryNonce = 0

    public init(
        face: BotFaceDescriptor?,
        botID: String,
        isMain: Bool,
        machineID: String? = nil,
        size: CGFloat,
        eyeColor: Color? = nil,
        loadAvatar: BotAvatarImageLoader? = nil
    ) {
        self.face = face
        self.botID = botID
        self.isMain = isMain
        self.machineID = machineID
        self.size = size
        self.eyeColor = eyeColor
        self.loadAvatar = loadAvatar
    }

    private var resolved: BotFaceResolvedPresentation {
        BotFaceResolvedPresentation.resolve(face: face, botID: botID, isMain: isMain)
    }

    private var resolvedEyeColor: Color {
        eyeColor ?? palette.screen.color
    }

    public var body: some View {
        switch resolved {
        case .image(let path, let crop, let fallback):
            let env = machineID ?? ""
            let maxPixelDimension = max(64, Int(ceil(size * 3)))
            let imageCacheKey = "bot-avatar|\(env)|\(path)|\(maxPixelDimension)"
            let taskID = "\(imageCacheKey)#\(retryNonce)"
            let cached = (loadedKey == imageCacheKey ? loadedImage : nil)
                ?? GoatImageCache.shared.cachedImage(forKey: imageCacheKey)
            Group {
                if let cached {
                    let radius = crop.cornerRadius(for: size)
                    let shape = RoundedRectangle(cornerRadius: radius, style: .continuous)
                    cached.swiftUIImage
                        .resizable()
                        .scaledToFill()
                        .frame(width: size, height: size)
                        .clipShape(shape)
                } else {
                    fallbackView(fallback)
                }
            }
            .task(id: taskID) {
                if let hit = GoatImageCache.shared.cachedImage(forKey: imageCacheKey) {
                    loadedKey = imageCacheKey
                    loadedImage = hit
                    isLoadingImage = false
                    return
                }
                guard loadedKey != imageCacheKey,
                      let loadAvatar,
                      !env.isEmpty || path.hasPrefix("file://") || path.hasPrefix("data:image/") else {
                    return
                }
                isLoadingImage = true
                defer { isLoadingImage = false }
                let delays: [UInt64] = [0, 600_000_000]
                for delay in delays {
                    if delay > 0 {
                        try? await Task.sleep(nanoseconds: delay)
                    }
                    guard !Task.isCancelled else { return }
                    guard let data = await BotAvatarImageCache.shared.load(
                        environmentID: env,
                        path: path,
                        fetcher: loadAvatar
                    ), !Task.isCancelled else {
                        continue
                    }
                    if let decoded = await GoatImageCache.shared.decode(
                        data: data,
                        key: imageCacheKey,
                        maxPixelDimension: maxPixelDimension
                    ), !Task.isCancelled {
                        loadedKey = imageCacheKey
                        loadedImage = decoded
                        return
                    }
                }
            }
            .onReceive(NotificationCenter.default.publisher(for: .goatLiveWorkspaceDidChange)) { _ in
                // Retry once a cold-launch connecting socket finishes coming online,
                // without cancelling an already in-flight avatar fetch.
                if !isLoadingImage
                    && loadedKey != imageCacheKey
                    && GoatImageCache.shared.cachedImage(forKey: imageCacheKey) == nil {
                    retryNonce &+= 1
                }
            }

        case .goatMark:
            GoatBotGlyphView(size: size, inkColor: palette.icon.color, eyeColor: resolvedEyeColor)

        case .preset(let preset, let colorHex):
            BotPresetFace(preset: preset, colorHex: colorHex, size: size, eyeColor: resolvedEyeColor)

        case .emoji(let text, let colorHex):
            emojiView(text: text, colorHex: colorHex)
        }
    }

    @ViewBuilder
    private func fallbackView(_ fallback: BotFaceFallback) -> some View {
        switch fallback {
        case .goatMark:
            GoatBotGlyphView(size: size, inkColor: palette.icon.color, eyeColor: resolvedEyeColor)
        case .preset(let preset, let colorHex):
            BotPresetFace(preset: preset, colorHex: colorHex, size: size, eyeColor: resolvedEyeColor)
        case .emoji(let text, let colorHex):
            emojiView(text: text, colorHex: colorHex)
        }
    }

    private func emojiView(text: String, colorHex: String) -> some View {
        let rgb = BotFacePresets.rgb(hex: colorHex)
        let bg = Color(red: rgb.red, green: rgb.green, blue: rgb.blue)
        let luminance = 0.2126 * rgb.red + 0.7152 * rgb.green + 0.0722 * rgb.blue
        let fg: Color = luminance > 0.58 ? GoatHexColor(hex: 0x18181B).color : GoatHexColor(hex: 0xFFFFFF).color
        return ZStack {
            Circle().fill(bg)
            Text(text)
                .font(.system(size: max(11, size * 0.52), weight: .semibold))
                .foregroundStyle(fg)
                .lineLimit(1)
                .minimumScaleFactor(0.5)
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
    }
}
