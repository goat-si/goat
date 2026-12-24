import Foundation

/// One action of the composer `+` menu.
public enum ComposerAttachmentAction: String, Sendable, Equatable, Hashable {
    case photoLibrary
    case takePhoto
    case chooseFiles
    case secret
    case mediaStudio
    case persistence
}

/// Items, gates and copy of the composer `+` menu. RN `ComposerAttachmentButton.tsx:34-56`,
/// `ThreadComposer.tsx:838-855`, `use-composer-attachment-actions.ts:65-89`, `threadPersistence.ts:8-39` (65516bca12).
public enum ComposerAttachmentMenuModel {
    public struct Context: Sendable, Equatable {
        public var fileAttachments: Bool
        public var isDraft: Bool
        public var hasMediaStudio: Bool
        public var offersPersistence: Bool
        public var persistenceEnabled: Bool
        public var offersSecret = false

        public init(
            fileAttachments: Bool,
            isDraft: Bool,
            hasMediaStudio: Bool,
            offersPersistence: Bool,
            persistenceEnabled: Bool
        ) {
            self.fileAttachments = fileAttachments
            self.isDraft = isDraft
            self.hasMediaStudio = hasMediaStudio
            self.offersPersistence = offersPersistence
            self.persistenceEnabled = persistenceEnabled
        }
    }

    public struct Item: Identifiable, Sendable, Equatable {
        public var id: String { action.rawValue }
        public let action: ComposerAttachmentAction
        public let title: String
        public let symbol: String
        public let subtitle: String?
        public let isChecked: Bool
    }

    public static var persistenceSubtitle: String { GoatL10n.sourceText("Keeps working on longer tasks in this thread. May use more time and tokens.") }

    /// Top to bottom as the person sees it (RN reverses its array because iOS draws the menu upward).
    public static func items(_ context: Context) -> [Item] {
        var result = [
            Item(action: .photoLibrary, title: GoatL10n.sourceText("Photo Library"), symbol: "photo", subtitle: nil, isChecked: false),
            Item(action: .takePhoto, title: GoatL10n.sourceText("Take Photo"), symbol: "camera", subtitle: nil, isChecked: false),
        ]
        if context.fileAttachments {
            result.append(Item(action: .chooseFiles, title: GoatL10n.sourceText("Choose Files"), symbol: "folder", subtitle: nil, isChecked: false))
        }
        if context.offersSecret {
            result.append(Item(action: .secret, title: SecretVaultL10n.pick("비공개 키", GoatL10n.sourceText("Secret")), symbol: "lock", subtitle: nil, isChecked: false))
        }
        if !context.isDraft && context.hasMediaStudio {
            result.append(
                Item(action: .mediaStudio, title: GoatL10n.sourceText("Media Studio"), symbol: "photo.on.rectangle", subtitle: nil, isChecked: false)
            )
        }
        if context.offersPersistence {
            result.append(
                Item(
                    action: .persistence,
                    title: GoatL10n.sourceText("Persistence mode"),
                    symbol: "repeat",
                    subtitle: persistenceSubtitle,
                    isChecked: context.persistenceEnabled
                )
            )
        }
        return result
    }

    /// Photo Library picks videos too only when uploads advertise a byte limit
    /// (`use-composer-attachment-actions.ts:72-75`).
    public static func includesVideos(_ capabilities: ComposerAttachmentCapabilities) -> Bool {
        capabilities.attachmentUploads && capabilities.maxUploadBytes != nil
    }

    /// RN picks at most 100 attachments in total (`chatAttachment.ts:14`).
    public static let maxAttachments = 100

    public static func remainingSlots(staged: Int) -> Int {
        max(0, maxAttachments - staged)
    }

    public static var photoLibraryLimitAlertTitle: String { GoatL10n.sourceText("Could not attach photo or video") }

    public static func attachmentLimitMessage(max: Int = maxAttachments) -> String {
        GoatL10n.sourceText("You can attach up to \(max) attachments per message.")
    }

    /// Decision when opening Photo Library (`use-composer-attachment-actions.ts:65-89`, `composerImages.ts:1039-1046`).
    public static func photoLibraryPresentation(staged: Int) -> ComposerPhotoLibraryPresentation {
        let remaining = remainingSlots(staged: staged)
        guard remaining > 0 else {
            return .atLimit(
                ComposerAlert(
                    title: photoLibraryLimitAlertTitle,
                    message: attachmentLimitMessage()
                )
            )
        }
        return .present(maxSelectionCount: remaining)
    }

    /// Flips the model's `persistenceMode` selection (`threadPersistence.ts:8-39`).
    public static func togglingPersistence(
        _ config: ComposerConfiguration,
        descriptors: [ProviderOptionDescriptor]
    ) -> ComposerConfiguration {
        guard ComposerProviderOptions.showsPersistence(descriptors) else { return config }
        let next = !ComposerProviderOptions.isPersistent(descriptors: descriptors, selections: config.optionSelections)
        var updated = config
        let selection = ProviderOptionSelection(id: "persistenceMode", value: .bool(next))
        if let index = updated.optionSelections.firstIndex(where: { $0.id == "persistenceMode" }) {
            updated.optionSelections[index] = selection
        } else {
            updated.optionSelections.append(selection)
        }
        return updated
    }
}

/// Why Take Photo opened no camera. RN `composerCameraRefusal.ts:13-36`.
public enum ComposerCameraRefusal: Sendable, Equatable {
    case permissionDenied
    case unavailable

    public var title: String {
        switch self {
        case .permissionDenied: return GoatL10n.sourceText("Camera access needed")
        case .unavailable: return GoatL10n.sourceText("Camera unavailable")
        }
    }

    public var message: String {
        switch self {
        case .permissionDenied:
            return GoatL10n.sourceText("Camera access was denied for this app. Open Settings to enable it.")
        case .unavailable:
            return GoatL10n.sourceText("This device has no camera to take a photo with. Choose one from your Photo Library instead.")
        }
    }

    public var offersSettings: Bool { self == .permissionDenied }
}

/// Result of opening Photo Library in the composer `+` menu.
public enum ComposerPhotoLibraryPresentation: Sendable, Equatable {
    case present(maxSelectionCount: Int)
    case atLimit(ComposerAlert)
}
