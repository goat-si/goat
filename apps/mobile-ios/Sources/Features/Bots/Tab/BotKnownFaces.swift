import Observation
import SwiftUI

/// The faces this phone has seen, by computer and bot. The workspace saved for a cold launch names its bots without their
/// faces, and a face made up from the bot's id would be the wrong one until the computer answers.
@Observable
@MainActor
final class BotKnownFaces {
    static let shared = BotKnownFaces(cache: .shared)

    private var faces: [String: BotFaceDescriptor] = [:]
    @ObservationIgnored private let cache: BotRosterDiskCache
    @ObservationIgnored private var loading: Task<Void, Never>?

    @ObservationIgnored private let rosters = NSHashTable<BotsViewModel>.weakObjects()

    init(cache: BotRosterDiskCache) { self.cache = cache }

    func face(machineID: String?, botID: String) -> BotFaceDescriptor? {
        guard let machineID, !machineID.isEmpty else { return nil }
        return faces[Self.key(machineID, botID)]
    }

    /// Reads the saved faces once, off the main thread.
    func load() async {
        let task = loading ?? Task { [weak self, cache] in
            let saved = await cache.loadKnownFaces()
            self?.faces.merge(saved) { live, _ in live }
        }
        loading = task
        await task.value
    }

    func record(_ bots: [BotRosterItem]) {
        for bot in bots {
            let key = Self.key(bot.machineID, bot.id)
            if let face = bot.face, faces[key] != face { faces[key] = face }
        }
    }

    /// A roster on screen that has to let go of a removed computer's bots. It is not kept alive.
    func watch(_ roster: BotsViewModel) { rosters.add(roster) }

    /// Forgets what this run still holds of one computer's bots. Clean the saved rosters first.
    func removeMachine(_ environmentID: String) async {
        for roster in rosters.allObjects { roster.forgetMachine(environmentID) }
        // Faces that are being read may be from before the saved rosters were cleaned.
        await loading?.value
        let kept = faces.filter { !$0.key.hasPrefix(environmentID + "\n") }
        if kept.count != faces.count { faces = kept }
    }

    nonisolated static func key(_ machineID: String, _ botID: String) -> String {
        machineID + "\n" + HostScopedThreadID.rawThreadID(from: botID)
    }
}

/// Photos that could not be loaded. The neutral circle gives way to the drawn face once a photo has failed for a while,
/// however often its row was rebuilt in between.
@Observable
@MainActor
final class BotPhotoFailures {
    static let shared = BotPhotoFailures()
    static let grace: Duration = .seconds(10)

    private var overdue: Set<String> = []
    @ObservationIgnored private var waiting: [String: Task<Void, Never>] = [:]

    func isOverdue(_ key: String) -> Bool { overdue.contains(key) }

    func noteFailure(_ key: String, grace: Duration = BotPhotoFailures.grace) {
        guard waiting[key] == nil, !overdue.contains(key) else { return }
        waiting[key] = Task { [weak self] in
            try? await Task.sleep(for: grace)
            guard !Task.isCancelled, let self else { return }
            self.waiting[key] = nil
            self.overdue.insert(key)
        }
    }

    func noteLoaded(_ key: String) {
        waiting.removeValue(forKey: key)?.cancel()
        if overdue.contains(key) { overdue.remove(key) }
    }
}

extension EnvironmentValues {
    /// True where every bot comes from a computer. A computer always names a bot's face, so one without is not known yet.
    @Entry var botFacesComeFromComputers = false
}

/// Stands in for a face that is not known or not loaded yet.
struct BotFacePlaceholder: View {
    @Environment(\.goatPalette) private var palette
    let size: CGFloat

    var body: some View {
        Circle()
            .fill(palette.recessedTray.color)
            .frame(width: size, height: size)
            .accessibilityHidden(true)
    }
}

/// Where a bot's photo is cached and how it is fetched. A photo from a computer is kept on this phone's disk, so the next
/// cold launch shows it before the computer answers; removing the computer removes it.
enum BotPhotoSource {
    static func cacheKey(environmentID: String, path: String, maxPixelDimension: Int, cache: GoatImageCache = .shared) -> String {
        if isOnComputer(path), !environmentID.isEmpty, let key = cache.diskCacheKey(environmentID: environmentID, path: path) {
            return "\(key)|\(maxPixelDimension)"
        }
        return "bot-avatar|\(environmentID)|\(path)|\(maxPixelDimension)"
    }

    static func load(
        environmentID: String, path: String, maxPixelDimension: Int, cache: GoatImageCache = .shared, loader: @escaping BotAvatarImageLoader
    ) async -> GoatCachedImage? {
        if isOnComputer(path), !environmentID.isEmpty, cache.diskCache != nil {
            return await cache.loadPenImage(environmentID: environmentID, path: path, maxPixelDimension: maxPixelDimension) { part in
                try await loader(environmentID, path).write(to: URL(fileURLWithPath: part))
                return contentType(path)
            }
        }
        guard let data = await BotAvatarImageCache.shared.load(environmentID: environmentID, path: path, fetcher: loader),
              !Task.isCancelled else { return nil }
        return await cache.decode(
            data: data, key: cacheKey(environmentID: environmentID, path: path, maxPixelDimension: maxPixelDimension, cache: cache),
            maxPixelDimension: maxPixelDimension
        )
    }

    private static func isOnComputer(_ path: String) -> Bool { path.hasPrefix("/api/") }

    private static func contentType(_ path: String) -> String {
        let name = path.split(separator: "?").first.map(String.init) ?? path
        return switch (name as NSString).pathExtension.lowercased() {
        case "jpg", "jpeg": "image/jpeg"
        case "webp": "image/webp"
        case "gif": "image/gif"
        default: "image/png"
        }
    }
}
