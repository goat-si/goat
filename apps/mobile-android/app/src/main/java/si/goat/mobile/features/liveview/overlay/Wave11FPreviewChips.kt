package si.goat.mobile.features.liveview.overlay

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.lifecycle.compose.LifecycleStartEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.map
import si.goat.mobile.features.liveview.devicepreview.threadDevicePreviews
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatEntryKey
import si.goat.mobile.navigation.LocalGoatNavigator

/**
 * The thread's open browser tabs and preview devices this app can show (RN floating-working-control.tsx:237-241). The thread's
 * one status pill above the composer counts them, and its sheet opens them, so they take no row of their own.
 */
internal data class ThreadPreviewActivity(
    val browserTabs: List<Wave11FBrowserTab> = emptyList(),
    val deviceCount: Int = 0,
    val browserRoute: GoatRoute.ThreadBrowserPreview? = null,
    val deviceRoute: GoatRoute.ThreadDevicePreview? = null,
)

/** Keeps the thread's devices current while the thread is on top and the app is open, and reads what of it can be opened. */
@Composable
internal fun rememberThreadPreviewActivity(surfaces: Wave11FThreadSurfaces): ThreadPreviewActivity {
    val navigator = LocalGoatNavigator.current
    val devices by surfaces.devicePreviewDevices.collectAsStateWithLifecycle()
    val browserTabs by surfaces.browserTabs.collectAsStateWithLifecycle()
    WatchThreadDevices(surfaces)
    val chips = wave11fPreviewChips(
        environmentId = surfaces.environmentId,
        threadId = surfaces.threadId,
        devices = devices,
        browserTabs = browserTabs,
        canOpenDevicePreview = navigator.canOpen(GoatRouteName.ThreadDevicePreview),
        canOpenBrowserPreview = navigator.canOpen(GoatRouteName.ThreadBrowserPreview),
    ).filter { navigator.canDraw(it.route) }
    val browserRoute = chips.firstOrNull { it.kind == Wave11FPreviewChipKind.BROWSER }?.route as? GoatRoute.ThreadBrowserPreview
    val deviceRoute = chips.firstOrNull { it.kind == Wave11FPreviewChipKind.DEVICE }?.route as? GoatRoute.ThreadDevicePreview
    return ThreadPreviewActivity(
        browserTabs = if (browserRoute != null) browserTabs else emptyList(),
        deviceCount = if (deviceRoute != null) devices?.let { threadDevicePreviews(it, surfaces.threadId).size } ?: 0 else 0,
        browserRoute = browserRoute,
        deviceRoute = deviceRoute,
    )
}

@Composable
private fun WatchThreadDevices(surfaces: Wave11FThreadSurfaces) {
    val source = surfaces.services.devicePreviewSource ?: return
    val focused = wave11fNavigationFocused(LocalGoatNavigator.current.stack, LocalGoatEntryKey.current)
    // The steps of the thread's agent, which opens nearly every device here.
    if (focused) LaunchedEffect(source, surfaces) {
        surfaces.automationFeed.map { feed -> feed.sumOf { it.activities.size } to feed.lastOrNull()?.activities?.lastOrNull()?.status }
            .distinctUntilChanged().drop(1).collect { source.refreshDevices(surfaces.scopedThreadKey) }
    }
    if (focused) LifecycleStartEffect(source, surfaces.scopedThreadKey) {
        val watch = source.watchDevices(surfaces.scopedThreadKey)
        onStopOrDispose { watch.close() }
    }
}
