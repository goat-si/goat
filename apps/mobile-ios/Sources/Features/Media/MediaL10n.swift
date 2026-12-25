import Foundation

/// Copy in the nine app languages for Media Studio, Lightbox, and Thread Media Viewer (`S2-P1-14`),
/// matching Android `values-ko/strings_a8_media.xml` and `values-ko/strings_android_native.xml` 1:1.
public enum MediaL10n {
    // MARK: - Navigation & Chrome

    public static func title(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Media", locale: locale) }
    public static func chooseImage(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Choose image", locale: locale) }
    public static func back(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Back", locale: locale) }
    public static func cancel(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Cancel", locale: locale) }
    public static func close(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Close", locale: locale) }
    public static func done(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Done", locale: locale) }
    public static func ok(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("OK", locale: locale) }
    public static func providers(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Providers", locale: locale) }

    // MARK: - Disconnected, Empty & Error States

    public static func connectHostTitle(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Connect a host", locale: locale) }
    public static func connectHostMessage(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Connect to a GOAT host to browse your library and generate media.", locale: locale)
    }
    public static func loadFailedTitle(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Load failed", locale: locale) }
    public static func loadFailedMessage(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Check your host connection and try again.", locale: locale)
    }
    public static func retry(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Retry", locale: locale) }
    public static func retrying(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Retrying…", locale: locale) }
    public static func emptyFilteredTitle(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Nothing here yet", locale: locale) }
    public static func emptyTitle(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("No media", locale: locale) }
    public static func emptyFilteredMessage(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Items matching this filter will appear here.", locale: locale)
    }
    public static func emptyMessage(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Describe an image or video below, or start with an idea.", locale: locale)
    }
    public static func showAll(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Show all", locale: locale) }
    public static func loadingLibrary(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Loading library", locale: locale) }
    public static func starterPrompts(locale: Locale = GoatL10n.activeLocale) -> [String] {
        [
            GoatL10n.sourceText("Quiet landscape", locale: locale),
            GoatL10n.sourceText("Paper sculpture", locale: locale),
            GoatL10n.sourceText("Night city", locale: locale),
        ]
    }

    // MARK: - Filters & Modes

    public static func filterLabel(_ filter: MediaLibraryFilter, locale: Locale = GoatL10n.activeLocale) -> String {
        switch filter {
        case .all: return GoatL10n.sourceText("All", locale: locale)
        case .images: return GoatL10n.sourceText("Images", locale: locale)
        case .videos: return GoatL10n.sourceText("Videos", locale: locale)
        case .saved: return GoatL10n.sourceText("Saved", locale: locale)
        }
    }

    public static func modeLabel(_ mode: MediaStudioMode, locale: Locale = GoatL10n.activeLocale) -> String {
        switch mode {
        case .image: return GoatL10n.sourceText("Image", locale: locale)
        case .video: return GoatL10n.sourceTextInContext("mode", "Video", locale: locale)
        case .edit: return GoatL10n.sourceText("Edit", locale: locale)
        }
    }

    public static func optionTitle(_ option: MediaStudioOptionKind, locale: Locale = GoatL10n.activeLocale) -> String {
        switch option {
        case .mode: return GoatL10n.sourceText("Mode", locale: locale)
        case .model: return GoatL10n.sourceText("Model", locale: locale)
        case .ratio: return GoatL10n.sourceText("Ratio", locale: locale)
        case .resolution: return GoatL10n.sourceText("Resolution", locale: locale)
        case .count: return GoatL10n.sourceText("Count", locale: locale)
        case .duration: return GoatL10n.sourceTextInContext("video", "Duration", locale: locale)
        }
    }

    public static func routeGroupTitle(_ routeKind: MediaRouteKind, locale: Locale = GoatL10n.activeLocale) -> String {
        routeKind == .byosCli
            ? GoatL10n.sourceText("Subscription CLI", locale: locale)
            : GoatL10n.sourceText("API key", locale: locale)
    }

    public static func seconds(_ value: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("\(value)s", locale: locale)
    }

    // MARK: - Prompt Capsule & Pending Jobs

    public static func describePlaceholder(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Describe…", locale: locale) }
    public static func promptLabel(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Prompt", locale: locale) }
    public static func removeImage(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Remove image", locale: locale) }
    public static func library(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Library", locale: locale) }
    public static func photos(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Photos", locale: locale) }
    public static func addImage(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Add image", locale: locale) }
    public static func connectKey(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Connect key", locale: locale) }
    public static func chooseModel(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Choose model", locale: locale) }
    public static func generate(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Generate", locale: locale) }
    public static func generating(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Generating", locale: locale) }
    public static func generationFailed(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Generation failed", locale: locale) }
    public static func dismiss(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Dismiss", locale: locale) }
    public static func couldNotAddImage(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Could not add image", locale: locale) }
    public static func pickAnImage(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Pick an image", locale: locale) }
    public static func noEnabledModels(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("No enabled models", locale: locale) }
    public static func tooManyReferences(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Too many reference images", locale: locale) }

    // MARK: - Providers Sheet

    public static func providersHint(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Only enabled and ready providers appear in the model picker.", locale: locale)
    }
    public static func noProvidersAvailable(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("No media providers are available on this host.", locale: locale)
    }
    public static func sectionSubscriptionLocal(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Subscription & local", locale: locale) }
    public static func sectionApiKeys(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("API keys", locale: locale) }
    public static func replaceKey(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Replace key", locale: locale) }
    public static func enterApiKey(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Enter API key", locale: locale) }
    public static func providerApiKeyLabel(_ providerName: String, locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("\(providerName) API key", locale: locale)
    }
    public static func save(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Save", locale: locale) }
    public static func remove(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Remove", locale: locale) }

    public static func providerStatusLabel(_ provider: MediaProviderStatus, locale: Locale = GoatL10n.activeLocale) -> String {
        if provider.routeKind == .byok {
            if provider.hasStoredKey { return GoatL10n.sourceText("Key saved", locale: locale) }
            if provider.detected { return GoatL10n.sourceText("From environment", locale: locale) }
            return GoatL10n.sourceText("Not set", locale: locale)
        }
        switch MediaStudioLogic.providerCliAuth(provider) {
        case .notInstalled: return GoatL10n.sourceText("Not installed", locale: locale)
        case .notSignedIn: return GoatL10n.sourceText("Not signed in", locale: locale)
        case .signedIn: return GoatL10n.sourceText("Signed in", locale: locale)
        }
    }

    public static func ratioDescriptor(_ ratio: String?, locale: Locale = GoatL10n.activeLocale) -> String? {
        let name: GoatL10nSourceText
        switch MediaStudioLogic.formatRatioDescriptor(ratio) {
        case "Square": name = "Square"
        case "Widescreen": name = "Widescreen"
        case "Vertical": name = "Vertical"
        case "Classic": name = "Classic"
        case "Portrait": name = "Portrait"
        case "Landscape": name = "Landscape"
        case "Cinema": name = "Cinema"
        case let other: return other
        }
        return GoatL10n.sourceTextInContext("ratio", name, locale: locale)
    }

    // MARK: - Errors & Sanitization

    public static func errRateLimit(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Too many requests. Please wait a moment and try again.", locale: locale)
    }
    public static func errAuth(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Authentication failed. Check your provider account or API key.", locale: locale)
    }
    public static func errNetwork(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Could not reach the host. Check your connection and try again.", locale: locale)
    }
    public static func errSafety(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("The request was blocked by safety filters. Try adjusting your prompt.", locale: locale)
    }
    public static func errTimeout(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("The request timed out. Please try again.", locale: locale)
    }
    public static func errLoadLibrary(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Could not load the library.", locale: locale)
    }
    public static func errLoadMore(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Could not load more.", locale: locale)
    }
    public static func errUpdateItem(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Could not update the item.", locale: locale)
    }
    public static func errDeleteItem(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Could not delete the item.", locale: locale)
    }
    public static func errUpdateProvider(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Could not update provider", locale: locale)
    }
    public static func errSaveApiKey(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Could not save API key", locale: locale)
    }
    public static func errRemoveApiKey(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Could not remove API key", locale: locale)
    }

    // MARK: - Viewers (MediaStudioViewer, ImageLightboxView, ThreadMediaViewer)

    public static func mediaUnavailable(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Media unavailable", locale: locale) }
    public static func imageUnavailable(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Image unavailable", locale: locale) }
    public static func videoUnavailable(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Video unavailable", locale: locale) }
    public static func retryingImage(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Retrying image…", locale: locale) }
    public static func imageUnavailableTapRetry(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Image unavailable · Tap to retry", locale: locale)
    }
    public static func retryVideo(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Retry video", locale: locale) }
    public static func unableToShare(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Unable to share", locale: locale) }
    public static func pleaseTryAgain(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Please try again.", locale: locale) }
    public static func deleteMediaTitle(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Delete media?", locale: locale) }
    public static func deleteMediaMessage(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("This cannot be undone.", locale: locale) }
    public static func delete(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Delete", locale: locale) }
    public static func info(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Info", locale: locale) }
    public static func before(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Before", locale: locale) }
    public static func after(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("After", locale: locale) }
    public static func share(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Share", locale: locale) }
    public static func favorite(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Favorite", locale: locale) }
    public static func edit(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Edit", locale: locale) }
    public static func reuse(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Reuse", locale: locale) }
    public static func copy(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Copy", locale: locale) }
    public static func copied(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Copied", locale: locale) }
    public static func closeViewer(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Close viewer", locale: locale) }
    public static func shareImage(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Share image", locale: locale) }
    public static func shareUnavailable(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Share unavailable", locale: locale) }
    public static func noImageAvailable(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("No image available", locale: locale) }
    public static func couldNotLoadImage(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Could not load image", locale: locale) }
    public static func loadingImage(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Loading image", locale: locale) }
    public static func previousImage(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Previous image", locale: locale) }
    public static func nextImage(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Next image", locale: locale) }
    public static func previousItem(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Previous item", locale: locale) }
    public static func nextItem(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Next item", locale: locale) }
    public static func resetZoom(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Reset zoom", locale: locale) }
    public static func zoomIn(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Zoom in", locale: locale) }
    public static func zoomPercent(_ percent: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Zoom \(percent) percent", locale: locale)
    }
    public static func imagePositionOf(position: Int, total: Int, isVideo: Bool = false, locale: Locale = GoatL10n.activeLocale) -> String {
        isVideo
            ? GoatL10n.sourceTextInContext("position", "Video \(position) of \(total)", locale: locale)
            : GoatL10n.sourceTextInContext("position", "Image \(position) of \(total)", locale: locale)
    }
    public static func defaultMediaTitle(isVideo: Bool, locale: Locale = GoatL10n.activeLocale) -> String {
        isVideo ? GoatL10n.sourceText("Video", locale: locale) : GoatL10n.sourceText("Image", locale: locale)
    }
    public static func closeMedia(isVideo: Bool, locale: Locale = GoatL10n.activeLocale) -> String {
        isVideo ? GoatL10n.sourceText("Close video", locale: locale) : GoatL10n.sourceText("Close image", locale: locale)
    }
    public static func previewFailed(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Preview failed", locale: locale) }
    public static func preparingPreview(locale: Locale = GoatL10n.activeLocale) -> String { GoatL10n.sourceText("Preparing preview…", locale: locale) }
}
