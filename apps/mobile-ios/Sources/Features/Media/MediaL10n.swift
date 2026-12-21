import Foundation

/// Locale-aware EN/KO copy for Media Studio, Lightbox, and Thread Media Viewer (`S2-P1-14`),
/// matching Android `values-ko/strings_a8_media.xml` and `values-ko/strings_android_native.xml` 1:1.
public enum MediaL10n {
    public static func isKorean(_ locale: Locale = GoatL10n.activeLocale) -> Bool {
        GoatL10n.isKoreanLocale(locale)
    }

    // MARK: - Navigation & Chrome

    public static func title(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "미디어" : "Media" }
    public static func chooseImage(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "이미지 선택" : "Choose image" }
    public static func back(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "뒤로" : "Back" }
    public static func cancel(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "취소" : "Cancel" }
    public static func close(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "닫기" : "Close" }
    public static func done(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "완료" : "Done" }
    public static func ok(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "확인" : "OK" }
    public static func providers(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "프로바이더" : "Providers" }

    // MARK: - Disconnected, Empty & Error States

    public static func connectHostTitle(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "호스트 연결" : "Connect a host" }
    public static func connectHostMessage(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale)
            ? "GOAT 호스트를 연결하면 라이브러리를 보고 미디어를 생성할 수 있습니다."
            : "Connect to a GOAT host to browse your library and generate media."
    }
    public static func loadFailedTitle(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "불러오지 못했어요" : "Load failed" }
    public static func loadFailedMessage(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "호스트 연결을 확인하고 다시 시도하세요." : "Check your host connection and try again."
    }
    public static func retry(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "다시 시도" : "Retry" }
    public static func retrying(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "다시 시도 중…" : "Retrying…" }
    public static func emptyFilteredTitle(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "아직 없어요" : "Nothing here yet" }
    public static func emptyTitle(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "미디어 없음" : "No media" }
    public static func emptyFilteredMessage(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "이 필터와 일치하는 항목이 여기에 표시됩니다." : "Items matching this filter will appear here."
    }
    public static func emptyMessage(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "아래에 이미지나 동영상을 설명하거나 아이디어로 시작해 보세요." : "Describe an image or video below, or start with an idea."
    }
    public static func showAll(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "모두 보기" : "Show all" }
    public static func loadingLibrary(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "라이브러리 불러오는 중" : "Loading library" }
    public static func starterPrompts(locale: Locale = GoatL10n.activeLocale) -> [String] {
        isKorean(locale) ? ["고요한 풍경", "종이 조각", "밤의 도시"] : MediaStudioLogic.starterPrompts
    }

    // MARK: - Filters & Modes

    public static func filterLabel(_ filter: MediaLibraryFilter, locale: Locale = GoatL10n.activeLocale) -> String {
        guard isKorean(locale) else { return filter.label }
        switch filter {
        case .all: return "전체"
        case .images: return "이미지"
        case .videos: return "동영상"
        case .saved: return "저장됨"
        }
    }

    public static func modeLabel(_ mode: MediaStudioMode, locale: Locale = GoatL10n.activeLocale) -> String {
        guard isKorean(locale) else { return mode.label }
        switch mode {
        case .image: return "이미지"
        case .video: return "비디오"
        case .edit: return "편집"
        }
    }

    public static func optionTitle(_ option: MediaStudioOptionKind, locale: Locale = GoatL10n.activeLocale) -> String {
        guard isKorean(locale) else { return option.title }
        switch option {
        case .mode: return "모드"
        case .model: return "모델"
        case .ratio: return "비율"
        case .resolution: return "해상도"
        case .count: return "개수"
        case .duration: return "길이"
        }
    }

    public static func routeGroupTitle(_ routeKind: MediaRouteKind, locale: Locale = GoatL10n.activeLocale) -> String {
        if isKorean(locale) {
            return routeKind == .byosCli ? "구독 CLI" : "API 키"
        }
        return routeKind == .byosCli ? "Subscription CLI" : "API key"
    }

    public static func seconds(_ value: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "\(value)초" : "\(value)s"
    }

    // MARK: - Prompt Capsule & Pending Jobs

    public static func describePlaceholder(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "설명 입력…" : "Describe…" }
    public static func promptLabel(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "프롬프트" : "Prompt" }
    public static func removeImage(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "이미지 제거" : "Remove image" }
    public static func library(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "라이브러리" : "Library" }
    public static func photos(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "사진" : "Photos" }
    public static func addImage(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "이미지 추가" : "Add image" }
    public static func connectKey(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "키 연결" : "Connect key" }
    public static func chooseModel(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "모델 선택" : "Choose model" }
    public static func generate(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "생성" : "Generate" }
    public static func generating(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "생성 중" : "Generating" }
    public static func generationFailed(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "생성 실패" : "Generation failed" }
    public static func dismiss(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "닫기" : "Dismiss" }
    public static func couldNotAddImage(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "이미지를 추가하지 못했어요" : "Could not add image" }
    public static func pickAnImage(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "이미지 선택" : "Pick an image" }
    public static func noEnabledModels(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "활성 모델 없음" : "No enabled models" }
    public static func tooManyReferences(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "참조 이미지가 너무 많습니다" : "Too many reference images" }

    // MARK: - Providers Sheet

    public static func providersHint(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale)
            ? "켜져 있고 준비된 프로바이더만 모델 선택창에 표시됩니다."
            : "Only enabled and ready providers appear in the model picker."
    }
    public static func noProvidersAvailable(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale)
            ? "이 호스트에서 사용할 수 있는 미디어 프로바이더가 없습니다."
            : "No media providers are available on this host."
    }
    public static func sectionSubscriptionLocal(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "구독 및 로컬 CLI" : "Subscription & local" }
    public static func sectionApiKeys(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "API 키" : "API keys" }
    public static func replaceKey(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "키 교체" : "Replace key" }
    public static func enterApiKey(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "API 키 입력" : "Enter API key" }
    public static func providerApiKeyLabel(_ providerName: String, locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "\(providerName) API 키" : "\(providerName) API key"
    }
    public static func save(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "저장" : "Save" }
    public static func remove(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "제거" : "Remove" }

    public static func providerStatusLabel(_ provider: MediaProviderStatus, locale: Locale = GoatL10n.activeLocale) -> String {
        let ko = isKorean(locale)
        if provider.routeKind == .byok {
            if provider.hasStoredKey { return ko ? "키 저장됨" : "Key saved" }
            if provider.detected { return ko ? "환경 변수" : "From environment" }
            return ko ? "미설정" : "Not set"
        }
        switch MediaStudioLogic.providerCliAuth(provider) {
        case .notInstalled: return ko ? "설치되지 않음" : "Not installed"
        case .notSignedIn: return ko ? "로그인 안 됨" : "Not signed in"
        case .signedIn: return ko ? "로그인됨" : "Signed in"
        }
    }

    public static func ratioDescriptor(_ ratio: String?, locale: Locale = GoatL10n.activeLocale) -> String? {
        guard let english = MediaStudioLogic.formatRatioDescriptor(ratio) else { return nil }
        guard isKorean(locale) else { return english }
        switch english {
        case "Square": return "사각형"
        case "Widescreen": return "와이드"
        case "Vertical": return "세로형"
        case "Classic": return "클래식"
        case "Portrait": return "세로"
        case "Landscape": return "가로"
        case "Cinema": return "시네마"
        default: return english
        }
    }

    // MARK: - Errors & Sanitization

    public static func errRateLimit(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "요청이 너무 많습니다. 잠시 후 다시 시도하세요." : "Too many requests. Please wait a moment and try again."
    }
    public static func errAuth(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "인증에 실패했습니다. 프로바이더 계정 또는 API 키를 확인하세요." : "Authentication failed. Check your provider account or API key."
    }
    public static func errNetwork(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "호스트에 연결할 수 없습니다. 연결 상태를 확인하고 다시 시도하세요." : "Could not reach the host. Check your connection and try again."
    }
    public static func errSafety(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "안전 필터에 의해 요청이 차단되었습니다. 프롬프트를 수정해 보세요." : "The request was blocked by safety filters. Try adjusting your prompt."
    }
    public static func errTimeout(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "요청 시간이 초과되었습니다. 다시 시도하세요." : "The request timed out. Please try again."
    }
    public static func errLoadLibrary(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "라이브러리를 불러올 수 없어요." : "Could not load the library."
    }
    public static func errLoadMore(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "더 불러올 수 없어요." : "Could not load more."
    }
    public static func errUpdateItem(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "항목을 업데이트할 수 없어요." : "Could not update the item."
    }
    public static func errDeleteItem(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "항목을 삭제할 수 없어요." : "Could not delete the item."
    }
    public static func errUpdateProvider(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "프로바이더를 업데이트할 수 없습니다" : "Could not update provider"
    }
    public static func errSaveApiKey(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "API 키를 저장할 수 없습니다" : "Could not save API key"
    }
    public static func errRemoveApiKey(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "API 키를 삭제할 수 없습니다" : "Could not remove API key"
    }

    // MARK: - Viewers (MediaStudioViewer, ImageLightboxView, ThreadMediaViewer)

    public static func mediaUnavailable(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "미디어를 사용할 수 없어요" : "Media unavailable" }
    public static func imageUnavailable(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "이미지를 사용할 수 없어요" : "Image unavailable" }
    public static func videoUnavailable(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "동영상을 사용할 수 없어요" : "Video unavailable" }
    public static func retryingImage(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "이미지 다시 불러오는 중…" : "Retrying image…" }
    public static func imageUnavailableTapRetry(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "이미지를 사용할 수 없어요 · 탭하여 다시 시도" : "Image unavailable · Tap to retry"
    }
    public static func retryVideo(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "동영상 다시 시도" : "Retry video" }
    public static func unableToShare(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "공유할 수 없어요" : "Unable to share" }
    public static func pleaseTryAgain(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "다시 시도해 주세요." : "Please try again." }
    public static func deleteMediaTitle(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "미디어를 삭제할까요?" : "Delete media?" }
    public static func deleteMediaMessage(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "이 작업은 되돌릴 수 없어요." : "This cannot be undone." }
    public static func delete(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "삭제" : "Delete" }
    public static func info(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "정보" : "Info" }
    public static func before(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "이전" : "Before" }
    public static func after(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "이후" : "After" }
    public static func share(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "공유" : "Share" }
    public static func favorite(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "즐겨찾기" : "Favorite" }
    public static func edit(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "편집" : "Edit" }
    public static func reuse(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "다시 사용" : "Reuse" }
    public static func copy(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "복사" : "Copy" }
    public static func copied(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "복사됨" : "Copied" }
    public static func closeViewer(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "이미지 뷰어 닫기" : "Close viewer" }
    public static func shareImage(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "이미지 공유" : "Share image" }
    public static func shareUnavailable(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "공유할 수 없음" : "Share unavailable" }
    public static func noImageAvailable(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "표시할 이미지가 없어요" : "No image available" }
    public static func couldNotLoadImage(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "이미지를 불러오지 못했어요" : "Could not load image" }
    public static func loadingImage(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "이미지 불러오는 중" : "Loading image" }
    public static func previousImage(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "이전 이미지" : "Previous image" }
    public static func nextImage(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "다음 이미지" : "Next image" }
    public static func previousItem(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "이전 항목" : "Previous item" }
    public static func nextItem(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "다음 항목" : "Next item" }
    public static func resetZoom(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "배율 초기화" : "Reset zoom" }
    public static func zoomIn(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "확대" : "Zoom in" }
    public static func zoomPercent(_ percent: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "배율 \(percent)%" : "Zoom \(percent) percent"
    }
    public static func imagePositionOf(position: Int, total: Int, isVideo: Bool = false, locale: Locale = GoatL10n.activeLocale) -> String {
        if isKorean(locale) {
            return "\(isVideo ? "동영상" : "이미지") \(total)개 중 \(position)번째"
        }
        return "\(isVideo ? "Video" : "Image") \(position) of \(total)"
    }
    public static func defaultMediaTitle(isVideo: Bool, locale: Locale = GoatL10n.activeLocale) -> String {
        if isKorean(locale) {
            return isVideo ? "동영상" : "이미지"
        }
        return isVideo ? "Video" : "Image"
    }
    public static func closeMedia(isVideo: Bool, locale: Locale = GoatL10n.activeLocale) -> String {
        if isKorean(locale) {
            return isVideo ? "동영상 닫기" : "이미지 닫기"
        }
        return isVideo ? "Close video" : "Close image"
    }
    public static func previewFailed(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "미리보기 실패" : "Preview failed" }
    public static func preparingPreview(locale: Locale = GoatL10n.activeLocale) -> String { isKorean(locale) ? "미리보기 준비 중…" : "Preparing preview…" }
}
