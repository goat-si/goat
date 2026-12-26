import Foundation
import Observation
import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Media actions target metadata matching RN `state/mediaActions.ts` and `ThreadFilesRouteScreen.tsx:647-662`.
public struct FileMediaActionsSource: Sendable, Equatable {
    public let name: String
    public let mimeType: String
    public let fullPath: String
    public let relativePath: String?
    public let environmentId: String

    public init(
        name: String,
        mimeType: String,
        fullPath: String,
        relativePath: String?,
        environmentId: String
    ) {
        self.name = name
        self.mimeType = mimeType
        self.fullPath = fullPath
        self.relativePath = relativePath
        self.environmentId = environmentId
    }
}

/// Identifiers for Files-screen media actions (`open-file` intentionally excluded per RN `ThreadFilesRouteScreen.tsx:793`).
public enum FileMediaActionID: String, Sendable, Equatable, Hashable {
    case copyFullPath = "copy-full-path"
    case copyRelativePath = "copy-relative-path"
    case copyImage = "copy-image"
    case save = "save"
}

/// One action item displayed in a file menu or long-press context menu.
public struct FileMediaAction: Identifiable, Sendable, Equatable {
    public let id: FileMediaActionID
    public let title: String
    public let systemImage: String
    public let isDisabled: Bool

    public init(id: FileMediaActionID, title: String, systemImage: String, isDisabled: Bool) {
        self.id = id
        self.title = title
        self.systemImage = systemImage
        self.isDisabled = isDisabled
    }
}

/// Errors produced by media copy/share operations with RN-aligned copy.
public enum FileMediaActionsError: LocalizedError, Sendable, Equatable {
    case imageLoadFailed
    case fileLoadFailed
    case sharingUnavailable

    public var errorDescription: String? {
        switch self {
        case .imageLoadFailed:
            return "The image could not be loaded. Reconnect and try again."
        case .fileLoadFailed:
            return "The file could not be loaded. Reconnect and try again."
        case .sharingUnavailable:
            return "Could not prepare the attachment for sharing."
        }
    }
}

/// Injectable platform hooks for clipboard and system share sheet so tests remain deterministic.
public struct FileMediaActionsPlatform: Sendable {
    public let copyText: @MainActor @Sendable (String) -> Void
    public let copyImageData: @MainActor @Sendable (Data, String) throws -> Void
    public let shareFile: @MainActor @Sendable (URL, FileMediaActionsSource) async throws -> Void

    public init(
        copyText: @escaping @MainActor @Sendable (String) -> Void,
        copyImageData: @escaping @MainActor @Sendable (Data, String) throws -> Void,
        shareFile: @escaping @MainActor @Sendable (URL, FileMediaActionsSource) async throws -> Void
    ) {
        self.copyText = copyText
        self.copyImageData = copyImageData
        self.shareFile = shareFile
    }

    public static var live: FileMediaActionsPlatform {
        FileMediaActionsPlatform(
            copyText: { text in
                #if canImport(UIKit)
                UIPasteboard.general.string = text
                GoatHaptics.shared.tactileStep()
                #elseif canImport(AppKit)
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(text, forType: .string)
                #endif
            },
            copyImageData: { data, _ in
                #if canImport(UIKit)
                guard let image = UIImage(data: data) else {
                    throw FileMediaActionsError.imageLoadFailed
                }
                UIPasteboard.general.image = image
                GoatHaptics.shared.tactileStep()
                #elseif canImport(AppKit)
                guard let image = NSImage(data: data) else {
                    throw FileMediaActionsError.imageLoadFailed
                }
                NSPasteboard.general.clearContents()
                NSPasteboard.general.writeObjects([image])
                #endif
            },
            shareFile: { url, _ in
                #if canImport(UIKit)
                try await Self.presentSystemShareSheet(fileURL: url)
                #else
                _ = url
                throw FileMediaActionsError.sharingUnavailable
                #endif
            }
        )
    }

    #if canImport(UIKit)
    @MainActor
    private static func presentSystemShareSheet(fileURL: URL) async throws {
        guard let presenter = topMostViewController() else {
            throw FileMediaActionsError.sharingUnavailable
        }
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            let activity = UIActivityViewController(activityItems: [fileURL], applicationActivities: nil)
            if let popover = activity.popoverPresentationController {
                popover.sourceView = presenter.view
                popover.sourceRect = CGRect(
                    x: presenter.view.bounds.midX,
                    y: presenter.view.bounds.midY,
                    width: 1,
                    height: 1
                )
                popover.permittedArrowDirections = []
            }
            var resumed = false
            activity.completionWithItemsHandler = { _, _, _, _ in
                guard !resumed else { return }
                resumed = true
                continuation.resume()
            }
            presenter.present(activity, animated: true)
        }
    }

    @MainActor
    private static func topMostViewController() -> UIViewController? {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        let keyWindow = scenes
            .flatMap(\.windows)
            .first(where: \.isKeyWindow)
            ?? scenes.flatMap(\.windows).first
        var current = keyWindow?.rootViewController
        while let presented = current?.presentedViewController {
            current = presented
        }
        return current
    }
    #endif
}

/// RN `state/mediaActions.ts:45-57,145-152,164-235` & `ThreadFilesRouteScreen.tsx:791-816`:
/// lists media actions, gates image copy and share by read access and busy state, keeps path copies always available,
/// and surfaces RN's exact failure alert copy.
@Observable
@MainActor
public final class FileMediaActionsModel {
    public let source: FileMediaActionsSource
    public var canReadMedia: Bool
    public private(set) var isSharing: Bool = false
    public private(set) var isCopying: Bool = false
    public var alert: (title: String, message: String)?

    private let loadData: () async throws -> Data
    private let platform: FileMediaActionsPlatform

    public convenience init(
        source: FileMediaActionsSource,
        canReadMedia: Bool,
        loadData: @escaping () async throws -> Data,
        readAccess: (@MainActor () async -> Bool)? = nil
    ) {
        self.init(source: source, canReadMedia: canReadMedia, loadData: loadData, platform: .live, readAccess: readAccess)
    }

    public init(
        source: FileMediaActionsSource,
        canReadMedia: Bool,
        loadData: @escaping () async throws -> Data,
        platform: FileMediaActionsPlatform,
        readAccess: (@MainActor () async -> Bool)? = nil
    ) {
        self.source = source
        self.canReadMedia = canReadMedia
        self.loadData = loadData
        self.platform = platform
        self.readAccess = readAccess
    }

    /// The host's current read grant, asked before an action fetches anything and again before it copies or shares
    /// (RN `canReadHostMedia`, `state/mediaActions.ts:34-41,65-68,83-84`). Without it the cached value stands.
    private let readAccess: (@MainActor () async -> Bool)?

    private func currentReadAccess() async -> Bool {
        if let readAccess { canReadMedia = await readAccess() }
        return canReadMedia
    }

    public var isBusy: Bool {
        isSharing || isCopying
    }

    public var actions: [FileMediaAction] {
        var result: [FileMediaAction] = [
            FileMediaAction(
                id: .copyFullPath,
                title: "Copy full path",
                systemImage: "doc.on.doc",
                isDisabled: false
            ),
        ]
        if let relativePath = source.relativePath, !relativePath.isEmpty {
            result.append(
                FileMediaAction(
                    id: .copyRelativePath,
                    title: "Copy relative path",
                    systemImage: "doc.on.doc",
                    isDisabled: false
                )
            )
        }
        if Self.isCopyableRasterImage(source.mimeType) {
            result.append(
                FileMediaAction(
                    id: .copyImage,
                    title: isCopying ? "Copying image…" : "Copy image",
                    systemImage: "doc.on.doc",
                    isDisabled: isSharing || isCopying || !canReadMedia
                )
            )
        }
        result.append(
            FileMediaAction(
                id: .save,
                title: isSharing ? "Opening share sheet…" : "Save or share",
                systemImage: "square.and.arrow.up",
                isDisabled: isSharing || isCopying || !canReadMedia
            )
        )
        return result
    }

    public func run(_ action: FileMediaAction) async {
        switch action.id {
        case .copyFullPath:
            platform.copyText(Self.formatFilePathForClipboard(source.fullPath))
        case .copyRelativePath:
            guard let relativePath = source.relativePath, !relativePath.isEmpty else { return }
            platform.copyText(Self.formatFilePathForClipboard(relativePath, hostPath: source.fullPath))
        case .copyImage:
            await copyImage()
        case .save:
            await share()
        }
    }

    public func dismissAlert() {
        alert = nil
    }

    @ObservationIgnored private var pendingTasks: [UUID: Task<Void, Never>] = [:]

    /// Runs an action from a menu; `cancelPending` stops it when its screen goes away, so a fetch that finishes
    /// later copies nothing and opens no share sheet (RN aborts its controller on unmount, `mediaActions.ts:62-65`).
    public func start(_ action: FileMediaAction) {
        let id = UUID()
        pendingTasks[id] = Task { [weak self] in
            await self?.run(action)
            self?.pendingTasks[id] = nil
        }
    }

    public func cancelPending() {
        pendingTasks.values.forEach { $0.cancel() }
        pendingTasks.removeAll()
    }

    /// Actions still running (tests).
    var pendingTaskCount: Int { pendingTasks.count }

    private func copyImage() async {
        guard Self.isCopyableRasterImage(source.mimeType), !isBusy else { return }
        isCopying = true
        defer { isCopying = false }
        guard await currentReadAccess(), !Task.isCancelled else { return }
        do {
            let data = try await loadData()
            guard !Task.isCancelled, await currentReadAccess(), !Task.isCancelled else { return }
            guard !data.isEmpty else { throw FileMediaActionsError.imageLoadFailed }
            try platform.copyImageData(data, source.mimeType)
        } catch {
            if !Task.isCancelled {
                alert = (title: "Could not copy image", message: Self.failureMessage(for: error))
            }
        }
    }

    private func share() async {
        guard !isBusy else { return }
        isSharing = true
        defer { isSharing = false }
        guard await currentReadAccess(), !Task.isCancelled else { return }
        var tempDir: URL?
        do {
            let data = try await loadData()
            guard !Task.isCancelled, await currentReadAccess(), !Task.isCancelled else { return }
            let directory = FileManager.default.temporaryDirectory
                .appendingPathComponent("goat-share-\(UUID().uuidString)", isDirectory: true)
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            tempDir = directory
            let fileURL = directory.appendingPathComponent(Self.sanitizedFileName(source.name))
            try data.write(to: fileURL, options: .atomic)
            guard !Task.isCancelled, canReadMedia else {
                try? FileManager.default.removeItem(at: directory)
                return
            }
            try await platform.shareFile(fileURL, source)
            try? FileManager.default.removeItem(at: directory)
        } catch {
            if let tempDir {
                try? FileManager.default.removeItem(at: tempDir)
            }
            if !Task.isCancelled {
                alert = (title: "Could not share file", message: Self.failureMessage(for: error))
            }
        }
    }

    /// RN `state/mediaActions.ts:27-30`: raster `image/*` MIME types excluding SVG.
    public static func isCopyableRasterImage(_ mimeType: String) -> Bool {
        let normalized = mimeType
            .split(separator: ";", maxSplits: 1, omittingEmptySubsequences: false)
            .first?
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased() ?? ""
        return normalized.hasPrefix("image/") && !normalized.contains("svg")
    }

    /// RN `packages/goat2-client/src/shared/mediaActions.ts:4-6` & `path.ts:1-22`.
    public static func formatFilePathForClipboard(_ path: String, hostPath: String? = nil) -> String {
        let reference = hostPath ?? path
        return isWindowsAbsolutePath(reference) ? path.replacingOccurrences(of: "/", with: "\\") : path
    }

    private static func isWindowsAbsolutePath(_ value: String) -> Bool {
        if value.hasPrefix("\\\\") { return true }
        guard value.count >= 2 else { return false }
        let first = value[value.startIndex]
        let secondIndex = value.index(after: value.startIndex)
        let second = value[secondIndex]
        guard first.isASCII && first.isLetter && second == ":" else { return false }
        let thirdIndex = value.index(after: secondIndex)
        if thirdIndex == value.endIndex { return true }
        let third = value[thirdIndex]
        return third == "/" || third == "\\"
    }

    private static func failureMessage(for error: any Error) -> String {
        let message = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
        return message.isEmpty ? "Try again." : message
    }

    /// Sanitizes attachment filename per RN `attachmentDownload.ts:19-46`.
    private static func sanitizedFileName(_ name: String) -> String {
        let base = name.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init) ?? ""
        var cleaned = ""
        for scalar in base.unicodeScalars {
            let v = scalar.value
            if v < 32 || (v >= 127 && v <= 159) {
                cleaned.append("_")
            } else {
                cleaned.unicodeScalars.append(scalar)
            }
        }
        let trimmed = cleaned.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty || trimmed.allSatisfy({ $0 == "." }) {
            return "attachment"
        }
        return trimmed.utf8.count <= 255 ? trimmed : String(trimmed.prefix(128))
    }
}

/// Reusable alert presenter for any view hosting a `FileMediaActionsModel` context menu or toolbar menu.
public struct FileMediaActionsAlertModifier: ViewModifier {
    @Environment(\.locale) private var locale
    let model: FileMediaActionsModel?

    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    private func localizedTitle(_ title: String) -> String {
        switch title {
        case "Could not copy image": return GoatL10n.sourceText("Could not copy image", locale: language)
        case "Could not share file": return GoatL10n.sourceText("Could not share file", locale: language)
        default: return title
        }
    }

    private func localizedMessage(_ message: String) -> String {
        switch message {
        case "The image could not be loaded. Reconnect and try again.":
            return GoatL10n.sourceText("The image could not be loaded. Reconnect and try again.", locale: language)
        case "The file could not be loaded. Reconnect and try again.":
            return GoatL10n.sourceText("The file could not be loaded. Reconnect and try again.", locale: language)
        case "Could not prepare the attachment for sharing.":
            return GoatL10n.sourceText("Could not prepare the attachment for sharing.", locale: language)
        case "Try again.": return GoatL10n.sourceText("Try again.", locale: language)
        default: return message
        }
    }

    public func body(content: Content) -> some View {
        let isPresented = Binding<Bool>(
            get: { model?.alert != nil },
            set: { presented in
                if !presented { model?.dismissAlert() }
            }
        )
        content.alert(
            localizedTitle(model?.alert?.title ?? ""),
            isPresented: isPresented,
            actions: {
                Button(GoatL10n.sourceText("OK", locale: language), role: .cancel) {
                    model?.dismissAlert()
                }
            },
            message: {
                Text(localizedMessage(model?.alert?.message ?? ""))
            }
        )
    }
}

public extension View {
    /// Presents failure alerts emitted by `FileMediaActionsModel` (`Could not copy image` / `Could not share file`).
    func fileMediaActionsAlert(_ model: FileMediaActionsModel?) -> some View {
        modifier(FileMediaActionsAlertModifier(model: model))
    }
}
