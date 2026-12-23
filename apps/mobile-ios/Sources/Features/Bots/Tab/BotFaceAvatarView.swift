import Foundation
import SwiftUI
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Deterministic derived bot face contract (`LANE-RS-8`, `derive_bot_face`).
public struct DerivedBotFaceContract: Sendable, Equatable, Hashable {
    public let shapeID: String
    public let shapeIndex: Int
    public let paletteID: String
    public let paletteIndex: Int
    public let colorHex: String
    public let accentForegroundHex: String
    public let isGoat: Bool
}

/// Canonical bridge to Rust `mobile_ui_contracts_ffi` (`LANE-RS-8`: `derive_bot_face`,
/// `validate_bot_avatar_path`, `is_valid_bot_avatar_path`).
public enum BotFaceContractBridge {
    private static let maxAvatarPathBytes = 2048
    private static let allowedPrefixes = ["/api/bots/avatars/", "/api/media-gen/file/"]
    private static let allowedExtensions: Set<String> = ["png", "jpg", "jpeg", "webp", "gif"]

    public static func deriveBotFace(botID: String) -> DerivedBotFaceContract {
        #if canImport(GoatClientCore)
        let derived = GoatClientCore.deriveBotFace(botId: botID)
        return DerivedBotFaceContract(
            shapeID: derived.shape,
            shapeIndex: Int(derived.shapeIndex),
            paletteID: derived.paletteId,
            paletteIndex: Int(derived.paletteIndex),
            colorHex: derived.accentHex,
            accentForegroundHex: derived.accentForegroundHex,
            isGoat: derived.isGoat
        )
        #else
        let face = BotFacePresets.face(from: botID)
        let clampedShape = max(0, min(face.shapeIndex, BotFacePresets.shapes.count - 1))
        let colorIndex = BotFacePresets.colors.firstIndex(where: { $0.hex == face.colorHex }) ?? 0
        let palette = BotFacePresets.colors[colorIndex]
        let bg = GoatThemePaletteBridge.parseHex(palette.hex, fallback: 0x18181B)
        let blackRatio = GoatHexColor(hex: 0x000000).contrastRatio(against: bg)
        let whiteRatio = GoatHexColor(hex: 0xFFFFFF).contrastRatio(against: bg)
        return DerivedBotFaceContract(
            shapeID: BotFacePresets.shapes[clampedShape].id,
            shapeIndex: clampedShape,
            paletteID: palette.id,
            paletteIndex: colorIndex,
            colorHex: palette.hex,
            accentForegroundHex: blackRatio >= whiteRatio ? "#000000" : "#FFFFFF",
            isGoat: false
        )
        #endif
    }

    public static func validateHostAvatarPath(_ raw: String) -> String? {
        #if canImport(GoatClientCore)
        return try? GoatClientCore.validateBotAvatarPath(path: raw)
        #else
        guard raw.utf8.count <= maxAvatarPathBytes else { return nil }
        guard raw.utf8.allSatisfy({ $0 >= 0x20 && $0 < 0x7F }) else { return nil }
        let trimmed = raw.trimmingCharacters(in: CharacterSet(charactersIn: " "))
        guard !trimmed.isEmpty, trimmed.utf8.allSatisfy({ $0 > 0x20 }) else { return nil }
        if trimmed.contains("\\") || trimmed.contains("..") || trimmed.contains("://")
            || trimmed.contains("#") || trimmed.contains("//")
        {
            return nil
        }
        let split = trimmed.split(separator: "?", maxSplits: 1, omittingEmptySubsequences: false)
        let pathPart = String(split[0])
        let queryPart = split.count == 2 ? String(split[1]) : nil

        guard let prefix = allowedPrefixes.first(where: { pathPart.hasPrefix($0) }) else { return nil }
        let remainder = pathPart.dropFirst(prefix.count)
        guard !remainder.isEmpty, !remainder.hasPrefix("/"), !remainder.hasSuffix("/") else { return nil }

        var lastSegment = ""
        for segment in remainder.split(separator: "/", omittingEmptySubsequences: false) {
            guard !segment.isEmpty, !segment.hasPrefix("."), !segment.hasSuffix(".") else { return nil }
            guard segment.utf8.allSatisfy({ isAllowedSegmentByte($0) }) else { return nil }
            lastSegment = String(segment)
        }
        guard let dot = lastSegment.lastIndex(of: ".") else { return nil }
        let stem = lastSegment[..<dot]
        let ext = lastSegment[lastSegment.index(after: dot)...].lowercased()
        guard !stem.isEmpty, !stem.hasPrefix("."), !stem.hasSuffix("."), allowedExtensions.contains(ext) else {
            return nil
        }
        if let queryPart, !isValidAvatarQuery(queryPart) {
            return nil
        }
        return trimmed
        #endif
    }

    public static func isValidHostAvatarPath(_ raw: String) -> Bool {
        #if canImport(GoatClientCore)
        return GoatClientCore.isValidBotAvatarPath(path: raw)
        #else
        return validateHostAvatarPath(raw) != nil
        #endif
    }

    #if !canImport(GoatClientCore)
    private static func isAllowedSegmentByte(_ b: UInt8) -> Bool {
        (b >= 0x30 && b <= 0x39)
            || (b >= 0x41 && b <= 0x5A)
            || (b >= 0x61 && b <= 0x7A)
            || b == 0x2E || b == 0x5F || b == 0x2D
    }

    private static func hexNibble(_ b: UInt8) -> UInt8? {
        if b >= 0x30 && b <= 0x39 { return b - 0x30 }
        if b >= 0x41 && b <= 0x46 { return b - 0x41 + 10 }
        if b >= 0x61 && b <= 0x66 { return b - 0x61 + 10 }
        return nil
    }

    private static func isValidAvatarQuery(_ query: String) -> Bool {
        guard !query.isEmpty, !query.contains("?") else { return false }
        for pair in query.split(separator: "&", omittingEmptySubsequences: false) {
            guard !pair.isEmpty else { return false }
            let key = pair.split(separator: "=", maxSplits: 1, omittingEmptySubsequences: false).first ?? ""
            guard !key.isEmpty else { return false }
            let bytes = Array(pair.utf8)
            var idx = 0
            while idx < bytes.count {
                let b = bytes[idx]
                if b == 0x25 {
                    guard idx + 2 < bytes.count,
                          let h1 = hexNibble(bytes[idx + 1]),
                          let h2 = hexNibble(bytes[idx + 2])
                    else { return false }
                    let decoded = (h1 << 4) | h2
                    if decoded <= 0x20 || decoded >= 0x7F
                        || decoded == 0x2E || decoded == 0x2F || decoded == 0x5C
                        || decoded == 0x23 || decoded == 0x25 || decoded == 0x3F
                    {
                        return false
                    }
                    idx += 3
                    continue
                }
                guard isAllowedSegmentByte(b) || b == 0x7E || b == 0x3D else { return false }
                idx += 1
            }
        }
        return true
    }
    #endif
}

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
            let derived = BotFaceContractBridge.deriveBotFace(botID: canonicalID)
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
        resolveExplicitColorHex(rawColor) ?? BotFaceContractBridge.deriveBotFace(botID: botID).colorHex
    }

    static func resolveExplicitColorHex(_ rawColor: String?) -> String? {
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
            return BotFaceContractBridge.isValidHostAvatarPath(raw)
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

/// Throttles and caps `.goatLiveWorkspaceDidChange`-driven avatar retries per cache key so
/// 20-host cold-launch notification bursts never trigger unbounded retry storms, while coalescing
/// a trailing retry if a host finishes connecting during cooldown (`P1-3`).
internal struct BotAvatarRetryGovernor: Equatable, Sendable {
    enum Decision: Equatable, Sendable {
        case retryNow
        case scheduleAfter(TimeInterval)
        case suppressed
    }

    static let maxRetries = 3
    static let baseCooldownSeconds: TimeInterval = 2.0

    private(set) var trackedKey: String = ""
    private(set) var retryCount: Int = 0
    private(set) var lastAttemptAt: Date?

    mutating func resetIfKeyChanged(_ key: String) {
        if trackedKey != key {
            trackedKey = key
            retryCount = 0
            lastAttemptAt = nil
        }
    }

    mutating func markLoadFailed(for key: String, at now: Date = Date()) {
        resetIfKeyChanged(key)
        lastAttemptAt = now
    }

    mutating func evaluateNotification(for key: String, now: Date = Date()) -> Decision {
        resetIfKeyChanged(key)
        guard retryCount < Self.maxRetries else { return .suppressed }
        let cooldown = Self.baseCooldownSeconds * Double(1 << retryCount)
        if let lastAttemptAt {
            let elapsed = now.timeIntervalSince(lastAttemptAt)
            if elapsed < cooldown {
                return .scheduleAfter(max(0.05, cooldown - elapsed))
            }
        }
        retryCount += 1
        lastAttemptAt = now
        return .retryNow
    }

    mutating func consumeScheduledRetry(for key: String, at now: Date = Date()) -> Bool {
        resetIfKeyChanged(key)
        guard retryCount < Self.maxRetries else { return false }
        retryCount += 1
        lastAttemptAt = now
        return true
    }

    mutating func shouldTriggerRetry(for key: String, now: Date = Date()) -> Bool {
        evaluateNotification(for: key, now: now) == .retryNow
    }
}

/// Unified bot face renderer shared across BotsTab hero, BotsTab roster rows, Bot Chat header,
/// and proactive bot update rows (1:1 parity with RN `GoatBotFaceAvatar`).
public struct BotFaceAvatarView: View {
    public let face: BotFaceDescriptor?
    public let botID: String
    public let isMain: Bool
    public let machineID: String?
    public let size: CGFloat
    /// No longer read: every client draws a face's eyes in the same colours (`BotFacePaint`).
    public let eyeColor: Color?
    public let loadAvatar: BotAvatarImageLoader?
    /// Lets a drawn face blink and look around. Pictures and emoji hold still, and so does a face without this.
    var motion: BotFaceMotionRequest?
    var cues: BotFaceCues?
    var isTouchable = false
    var knownFaces = BotKnownFaces.shared
    var photoFailures = BotPhotoFailures.shared
    @Environment(\.botFacesComeFromComputers) private var facesComeFromComputers

    @State private var loadedImage: GoatCachedImage?
    @State private var loadedKey: String?
    @State private var isLoadingImage = false
    @State private var retryNonce = 0
    @State private var retryGovernor = BotAvatarRetryGovernor()
    @State private var trailingRetryTask: Task<Void, Never>?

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

    /// Nil while this phone does not know the face yet.
    private var resolved: BotFaceResolvedPresentation? {
        let face = face ?? knownFaces.face(machineID: machineID, botID: botID)
        if face == nil, facesComeFromComputers, machineID?.isEmpty == false { return nil }
        return BotFaceResolvedPresentation.resolve(face: face, botID: botID, isMain: isMain)
    }

    public var body: some View {
        presentation
            .task(id: face == nil) { if face == nil { await knownFaces.load() } }
    }

    @ViewBuilder
    private var presentation: some View {
        switch resolved {
        case nil:
            BotFacePlaceholder(size: size)

        case .image(let path, let crop, let fallback)?:
            let env = machineID ?? ""
            let maxPixelDimension = max(64, Int(ceil(size * 3)))
            let imageCacheKey = BotPhotoSource.cacheKey(environmentID: env, path: path, maxPixelDimension: maxPixelDimension)
            let canLoad = loadAvatar != nil && (!env.isEmpty || path.hasPrefix("file://") || path.hasPrefix("data:image/"))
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
                } else if canLoad, !photoFailures.isOverdue(imageCacheKey) {
                    BotFacePlaceholder(size: size)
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
                guard loadedKey != imageCacheKey, canLoad, let loadAvatar else { return }
                isLoadingImage = true
                defer { isLoadingImage = false }
                let delays: [UInt64] = [0, 600_000_000]
                for delay in delays {
                    if delay > 0 {
                        try? await Task.sleep(nanoseconds: delay)
                    }
                    guard !Task.isCancelled else { return }
                    if let decoded = await BotPhotoSource.load(
                        environmentID: env,
                        path: path,
                        maxPixelDimension: maxPixelDimension,
                        loader: loadAvatar
                    ), !Task.isCancelled {
                        photoFailures.noteLoaded(imageCacheKey)
                        trailingRetryTask?.cancel()
                        trailingRetryTask = nil
                        loadedKey = imageCacheKey
                        loadedImage = decoded
                        return
                    }
                }
                if !Task.isCancelled {
                    retryGovernor.markLoadFailed(for: imageCacheKey)
                    photoFailures.noteFailure(imageCacheKey)
                }
            }
            .onReceive(
                NotificationCenter.default.publisher(for: .goatLiveWorkspaceDidChange)
                    .receive(on: DispatchQueue.main)
            ) { _ in
                // Retry once a cold-launch connecting socket finishes coming online,
                // throttled with a coalesced trailing retry and capped at 3 across 20-host bursts (`P1-3`).
                guard !isLoadingImage,
                      loadedKey != imageCacheKey,
                      GoatImageCache.shared.cachedImage(forKey: imageCacheKey) == nil else {
                    return
                }
                switch retryGovernor.evaluateNotification(for: imageCacheKey) {
                case .retryNow:
                    trailingRetryTask?.cancel()
                    trailingRetryTask = nil
                    retryNonce &+= 1
                case .scheduleAfter(let delaySeconds):
                    guard trailingRetryTask == nil else { return }
                    let keyForTask = imageCacheKey
                    trailingRetryTask = Task { @MainActor in
                        defer { trailingRetryTask = nil }
                        try? await Task.sleep(nanoseconds: UInt64(delaySeconds * 1_000_000_000))
                        guard !Task.isCancelled,
                              !isLoadingImage,
                              loadedKey != keyForTask,
                              GoatImageCache.shared.cachedImage(forKey: keyForTask) == nil,
                              retryGovernor.consumeScheduledRetry(for: keyForTask) else {
                            return
                        }
                        retryNonce &+= 1
                    }
                case .suppressed:
                    break
                }
            }
            .onDisappear {
                trailingRetryTask?.cancel()
                trailingRetryTask = nil
            }
            .onChange(of: imageCacheKey) { _, _ in
                trailingRetryTask?.cancel()
                trailingRetryTask = nil
            }

        case .goatMark?:
            drawn(goat)

        case .preset(let preset, let colorHex)?:
            drawn(.preset(preset, colorHex: colorHex))

        case .emoji(let text, let colorHex)?:
            emojiView(text: text, colorHex: colorHex)
        }
    }

    private func drawn(_ drawing: BotDrawnFace.Drawing) -> some View {
        BotDrawnFace(
            drawing: drawing, size: size, seed: HostScopedThreadID.rawThreadID(from: botID), request: motion, cues: cues, isTouchable: isTouchable
        )
    }

    private var goat: BotDrawnFace.Drawing {
        .goat(colorHex: BotFacePaint.goatColor((face ?? knownFaces.face(machineID: machineID, botID: botID))?.color))
    }

    /// How this face says what its bot does.
    func moving(_ request: BotFaceMotionRequest?) -> BotFaceAvatarView {
        var view = self
        view.motion = request
        return view
    }

    /// For a large face where a tap does nothing else: it answers taps and drags. `cues` also brings it what happens on
    /// the screen around it.
    func touchable(_ cues: BotFaceCues? = nil) -> BotFaceAvatarView {
        var view = hearing(cues)
        view.isTouchable = true
        return view
    }

    func hearing(_ cues: BotFaceCues?) -> BotFaceAvatarView {
        var view = self
        view.cues = cues
        return view
    }

    @ViewBuilder
    private func fallbackView(_ fallback: BotFaceFallback) -> some View {
        switch fallback {
        case .goatMark:
            BotDrawnFace(drawing: goat, size: size)
        case .preset(let preset, let colorHex):
            BotDrawnFace(drawing: .preset(preset, colorHex: colorHex), size: size)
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
