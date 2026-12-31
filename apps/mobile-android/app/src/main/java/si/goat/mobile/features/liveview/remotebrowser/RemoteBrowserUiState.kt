package si.goat.mobile.features.liveview.remotebrowser

import si.goat.mobile.R
import si.goat.mobile.features.liveview.overlay.Wave11FText

private val REASONS_WITHOUT_A_TAB = setOf("windowGone", "windowUnknown")

/** The agent's run ended by itself. The host calls that "stopped", like a stop by a person used to be called. */
internal const val REMOTE_BROWSER_FINISHED_REASON = "finished"

/** There is no page, window or stream here, so nothing on this screen could act on one. */
private val REASONS_WITHOUT_AN_ITEM = REASONS_WITHOUT_A_TAB + setOf(
    "disconnected", "stopped", REMOTE_BROWSER_FINISHED_REASON, "host_unsupported", "unsupported", "remote_unsupported",
    "permission_denied", "not_authorized",
)

data class RemoteBrowserUiState(
    val control: RemoteBrowserControlState,
    val liveAccess: RemoteBrowserLiveAccess = RemoteBrowserLiveAccess.CONTROL,
    val phoneMayOperate: Boolean = true,
    val hostAdvertisesControl: Boolean = true,
    val hostAdvertisesStop: Boolean = false,
    val remoteMachineName: String? = null,
    val frame: RemoteBrowserFrame.Image? = null,
    val streamUnavailableReason: String? = null,
    val tabs: List<RemoteBrowserTab> = emptyList(),
    val ownersReady: Boolean = false,
    val selectedTabId: String? = null,
    val addressText: String = "",
    val addressError: Wave11FText? = null,
    val addressOpening: Boolean = false,
    /** The address of a page for a tab of its own, in the form or the new tab dialog. */
    val pageAddress: String = "",
    val pageError: Wave11FText? = null,
    val askingForNewTab: Boolean = false,
    val textDraft: String = "",
    val stopInFlight: Boolean = false,
    val browserStopped: Boolean = false,
    val desktopStopped: Boolean = false,
    val stopAckAtMs: Long? = null,
    /** The computer's own word on whether a person stopped computer use there. Null while it has not said. */
    val emergencyStopped: Boolean? = null,
    /** An agent of this thread uses a browser, the screen or a device right now. */
    val agentStepRunning: Boolean = false,
    /** The person closed the last tab here, so the screen has nothing left to show. */
    val leaveRequested: Boolean = false,
    val pendingReleaseCount: Int = 0,
    val takeInFlight: Boolean = false,
    /** Control goes back for good while the agent hears that its step is done. */
    val isHandingBack: Boolean = false,
    /** The tab a close is under way for; one close runs at a time (web hostBrowserTabClose.ts:7). */
    val closingTabId: String? = null,
    val knownUrlsByTabId: Map<String, String> = emptyMap(),
    val errorMessage: Wave11FText? = null,
) {
    /** RN BrowserPreviewRouteScreen.tsx:323-337: stopped and OFF take precedence over stream reasons. */
    val unavailableReason: String?
        get() = when {
            desktopStopped || (control.surface == RemoteBrowserSurface.DESKTOP && emergencyStopped == true) -> "stopped"
            liveAccess == RemoteBrowserLiveAccess.OFF -> "live_access_off"
            streamUnavailableReason == "stopped" && !browserStopped -> REMOTE_BROWSER_FINISHED_REASON
            streamUnavailableReason != null -> streamUnavailableReason
            control.surface == RemoteBrowserSurface.BROWSER && ownersReady && tabs.isEmpty() && frame == null -> "windowGone"
            else -> null
        }

    val hasNothingToControl: Boolean
        get() = frame == null && unavailableReason in REASONS_WITHOUT_AN_ITEM

    /** A picture, or a page or window that is open and only covered for now. */
    val hasLiveItem: Boolean
        get() = unavailableReason.let { reason -> if (reason == null) frame != null else reason !in REASONS_WITHOUT_AN_ITEM && reason != "live_access_off" }

    val hasControlLease: Boolean
        get() = control.controller == RemoteBrowserController.YOU && control.canOperate

    val isPrivacyCurtainVisible: Boolean
        get() = unavailableReason == REMOTE_BROWSER_PRIVACY_REASON

    val takeControlBlocked: Boolean
        get() = remoteBrowserReasonBlocksTakeControl(unavailableReason)

    val canTakeControl: Boolean
        get() = phoneMayOperate && hostAdvertisesControl && liveAccess == RemoteBrowserLiveAccess.CONTROL &&
            control.controller != RemoteBrowserController.ANOTHER_VIEWER && !hasControlLease &&
            !takeControlBlocked && !desktopStopped && !stopInFlight &&
            pendingReleaseCount == 0 && !takeInFlight && !addressOpening && !isHandingBack

    /** RN BrowserPreviewRouteScreen.tsx:760: Release control disables while release, open, or stop is in flight. */
    val canReleaseControl: Boolean
        get() = hasControlLease && pendingReleaseCount == 0 && !addressOpening && !stopInFlight

    val agentTabs: List<RemoteBrowserTab>
        get() = tabs.filter { it.owner == RemoteBrowserTabOwner.AGENT }

    val activeTabClosability: RemoteBrowserTabClosability
        get() = closabilityFor(selectedTabId)

    fun closabilityFor(tabId: String?): RemoteBrowserTabClosability =
        RemoteBrowserTabClosability.resolve(
            surface = control.surface,
            phoneMayOperate = phoneMayOperate,
            hostAdvertisesControl = hostAdvertisesControl,
            liveAccess = liveAccess,
            tabId = tabId,
            tabs = tabs,
            ownersReady = ownersReady,
            unavailableReason = unavailableReason,
        )

    /**
     * Unified 1:1 closability: agent tabs (and unlisted tabs when `!ownersReady` on no-list hosts) are closable;
     * personal PC tabs (`PERSON`) stay visible in UI with an explainer (`activeTabClosability == BLOCKED_PERSONAL_PC_TAB`).
     */
    val canCloseTab: Boolean
        get() = activeTabClosability.isClosable && closingTabId == null

    val showsTabsSheetTrigger: Boolean
        get() = control.surface == RemoteBrowserSurface.BROWSER && (tabs.isNotEmpty() || canOpenPage || canCloseTab)

    val activeTabKnownUrl: String?
        get() {
            if (control.surface != RemoteBrowserSurface.BROWSER) return null
            val tabId = selectedTabId ?: return null
            val fromTab = tabs.firstOrNull { it.tabId == tabId }?.url?.trim()?.takeIf { it.isNotEmpty() }
            return fromTab ?: knownUrlsByTabId[tabId]
        }

    val activeTabDisplayHost: String?
        get() = RemoteBrowserHostUrl.displayHost(activeTabKnownUrl)

    val canInteract: Boolean
        get() = hasControlLease && phoneMayOperate && hostAdvertisesControl &&
            liveAccess == RemoteBrowserLiveAccess.CONTROL && !stopInFlight && !desktopStopped && unavailableReason == null &&
            (frame != null || !showsNewestTab)

    /** Without a selected tab a browser shows the newest one. Only the picture says which page that is. */
    val showsNewestTab: Boolean
        get() = control.surface == RemoteBrowserSurface.BROWSER && selectedTabId.isNullOrBlank()

    /** The host opens a page for anyone who may operate here, without control of a tab (live_control/navigate.rs). */
    val canOpenPage: Boolean
        get() = control.surface == RemoteBrowserSurface.BROWSER && phoneMayOperate && hostAdvertisesControl &&
            liveAccess == RemoteBrowserLiveAccess.CONTROL && !stopInFlight &&
            (unavailableReason == null || unavailableReason in REASONS_WITHOUT_A_TAB)

    val canSubmitPage: Boolean
        get() = canOpenPage && !addressOpening && pageAddress.isNotBlank()

    /** Nothing to look at yet: the thread has no tab, or the one that was here is closed. */
    val showsOpenPageForm: Boolean
        get() = canOpenPage && frame == null &&
            (unavailableReason == "windowGone" || (unavailableReason == "windowUnknown" && selectedTabId.isNullOrBlank()))

    val showsAddressBar: Boolean
        get() = !showsOpenPageForm && !hasNothingToControl && control.surface == RemoteBrowserSurface.BROWSER &&
            phoneMayOperate && hostAdvertisesControl && liveAccess != RemoteBrowserLiveAccess.VIEW

    /** Dock renders the interactive address input only while in Direct Control (`PHIL-02` clean View Mode). */
    val showsInteractiveAddressBar: Boolean
        get() = showsAddressBar && hasControlLease

    val canStop: Boolean
        get() = hostAdvertisesStop && phoneMayOperate && unavailableReason != "disconnected" && !desktopStopped && !browserStopped

    /**
     * Stop ends all agent control on that computer, so the button shows only where an agent acts on something visible.
     * A tap still counts when the step ends in the same moment, see [canStop].
     */
    val showStop: Boolean
        get() = canStop && hasLiveItem && agentStepRunning

    val unavailableMessage: Wave11FText?
        get() = unavailableReason?.let { describeRemoteBrowserUnavailable(it, control.surface) }

    /** RN notice chain only. The stopped sentence is a separate line. */
    val statusNotice: Wave11FText?
        get() = when {
            control.controller == RemoteBrowserController.ANOTHER_VIEWER ->
                Wave11FText.Res(R.string.w11f_remote_another_viewer_in_control)
            !phoneMayOperate -> Wave11FText.Res(R.string.w11f_remote_no_permission_take_control)
            !hostAdvertisesControl && unavailableReason == null ->
                Wave11FText.Res(R.string.w11f_remote_live_control_not_enabled)
            liveAccess == RemoteBrowserLiveAccess.VIEW ->
                remoteBrowserLiveAccessMessage(RemoteBrowserLiveAccess.VIEW, control.surface)
            else -> null
        }

    val showsCursor: Boolean
        get() = shouldDrawRemoteBrowserCursor(frame?.cursor, canInteract, unavailableReason)
}

/**
 * Without a selected tab the new stream shows the newest one, which need not be the one that was on screen or controlled before.
 * What the view knew of that one goes. It does not select a tab for that: control ends with the stream it was taken on.
 */
internal fun RemoteBrowserUiState.atStreamStart(): RemoteBrowserUiState =
    if (showsNewestTab) copy(frame = null, control = if (hasControlLease) control else control.copy(tabId = null)) else this

/** An emergency stop holds until a picture that was taken after it. */
internal fun RemoteBrowserUiState.isStoppedFor(frame: RemoteBrowserFrame.Image): Boolean {
    val captured = frame.capturedAtMs
    return desktopStopped && !(captured != null && stopAckAtMs != null && captured > stopAckAtMs)
}

internal fun RemoteBrowserUiState.showing(frame: RemoteBrowserFrame.Image): RemoteBrowserUiState =
    if (isStoppedFor(frame)) this else copy(frame = frame, streamUnavailableReason = null, desktopStopped = false)
