package si.goat.mobile.features.settings

import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import java.net.URI
import si.goat.mobile.core.AppThemeMode
import si.goat.mobile.features.diagnostics.CutoverGatedDiagnosticsService
import si.goat.mobile.features.diagnostics.DiagnosticsScreen
import si.goat.mobile.features.diagnostics.DiagnosticsService
import si.goat.mobile.features.diagnostics.PreviewDiagnosticsService
import si.goat.mobile.features.diagnostics.RedactedDiagnosticsExport
import si.goat.mobile.features.diagnostics.UnconfiguredDiagnosticsService
import si.goat.mobile.features.fleetcontrol.CutoverGatedFleetControlService
import si.goat.mobile.features.fleetcontrol.FleetControlScreen
import si.goat.mobile.features.fleetcontrol.FleetControlService
import si.goat.mobile.features.fleetcontrol.PreviewFleetControlService
import si.goat.mobile.features.fleetcontrol.UnconfiguredFleetControlService
import si.goat.mobile.features.machines.CutoverGatedMachinesService
import si.goat.mobile.features.machines.MachinesScreen
import si.goat.mobile.features.machines.MachinesService
import si.goat.mobile.features.machines.PreviewMachinesService
import si.goat.mobile.features.machines.UnconfiguredMachinesService
import si.goat.mobile.features.notifications.CutoverGatedNotificationsService
import si.goat.mobile.features.notifications.NotificationDeepLinkTarget
import si.goat.mobile.features.notifications.NotificationsScreen
import si.goat.mobile.features.notifications.NotificationsService
import si.goat.mobile.features.notifications.PreviewNotificationsService
import si.goat.mobile.features.notifications.UnconfiguredNotificationsService

/**
 * Canonical routes owned by M4-C mirroring iOS `M4CRoute` so `M3-INT` plugs all 5 screens
 * into Android shell navigation in 5 lines.
 */
enum class M4CRoute(
    val slug: String,
    val title: String,
) {
    SETTINGS("settings", "Settings"),
    MACHINES("machines", "Machines & Connections"),
    FLEET_CONTROL("fleet", "Bot & Fleet Control"),
    NOTIFICATIONS("notifications", "Notifications"),
    DIAGNOSTICS("diagnostics", "Diagnostics"),
    ;

    val canonicalPath: String
        get() = "/m4c/$slug"
}

data class M4CServiceContainer(
    val settings: SettingsService,
    val machines: MachinesService,
    val fleetControl: FleetControlService,
    val notifications: NotificationsService,
    val diagnostics: DiagnosticsService,
    val biometricAuthorizer: M4CBiometricAuthorizer = FailClosedM4CBiometricAuthorizer(),
) {
    fun cutoverGated(gate: M4CCutoverGateProvider): M4CServiceContainer = M4CServiceContainer(
        settings = CutoverGatedSettingsService(settings, gate),
        machines = CutoverGatedMachinesService(machines, gate),
        fleetControl = CutoverGatedFleetControlService(fleetControl, gate),
        notifications = CutoverGatedNotificationsService(notifications, gate),
        diagnostics = CutoverGatedDiagnosticsService(diagnostics, gate),
        biometricAuthorizer = biometricAuthorizer,
    )

    companion object {
        fun unconfigured(): M4CServiceContainer = M4CServiceContainer(
            settings = UnconfiguredSettingsService(),
            machines = UnconfiguredMachinesService(),
            fleetControl = UnconfiguredFleetControlService(),
            notifications = UnconfiguredNotificationsService(),
            diagnostics = UnconfiguredDiagnosticsService(),
            biometricAuthorizer = FailClosedM4CBiometricAuthorizer(),
        )

        fun preview(
            biometricAuthorizer: M4CBiometricAuthorizer = FailClosedM4CBiometricAuthorizer(),
        ): M4CServiceContainer = M4CServiceContainer(
            settings = PreviewSettingsService(),
            machines = PreviewMachinesService(),
            fleetControl = PreviewFleetControlService(),
            notifications = PreviewNotificationsService(),
            diagnostics = PreviewDiagnosticsService(),
            biometricAuthorizer = biometricAuthorizer,
        )
    }
}

object M4CRouteRegistry {
    val allRoutes: List<M4CRoute> = M4CRoute.entries
    private val allowedSchemes = setOf("goat2", "goat2-native", "goat2-native-dev")

    fun resolve(uriOrPath: String): M4CRoute? {
        val trimmed = uriOrPath.trim()
        if (trimmed.isEmpty() ||
            trimmed.contains('%') ||
            trimmed.contains('\\') ||
            trimmed.contains('?') ||
            trimmed.contains('#') ||
            !trimmed.all { it.code in 0x21..0x7E }
        ) {
            return null
        }
        if (trimmed.startsWith("/m4c/")) {
            val parts = trimmed.split('/').filter { it.isNotEmpty() }
            if (parts.size != 2 || parts[0] != "m4c") return null
            return routeForSlug(parts[1].lowercase())
        }
        val uri = try {
            URI(trimmed)
        } catch (_: Exception) {
            return null
        }
        val scheme = uri.scheme?.lowercase() ?: return null
        if (scheme !in allowedSchemes) return null
        if (uri.rawUserInfo != null || uri.port != -1 || uri.rawQuery != null || uri.rawFragment != null) {
            return null
        }
        val rawPath = uri.rawPath.orEmpty()
        if (rawPath.isNotEmpty() && rawPath != "/") return null
        val host = uri.host?.lowercase() ?: return null
        return routeForSlug(host)
    }

    private fun routeForSlug(slug: String): M4CRoute? = when (slug) {
        "settings" -> M4CRoute.SETTINGS
        "machines", "connections" -> M4CRoute.MACHINES
        "fleet", "fleet-control", "bots-control" -> M4CRoute.FLEET_CONTROL
        "notifications", "alerts" -> M4CRoute.NOTIFICATIONS
        "diagnostics", "health" -> M4CRoute.DIAGNOSTICS
        else -> null
    }
}

data class M4CScreenCallbacks(
    val onNavigateBack: (() -> Unit)? = null,
    val onAppearanceApplied: ((AppThemeMode) -> Unit)? = null,
    val onPairNewMachine: (() -> Unit)? = null,
    val onOpenDeepLink: ((NotificationDeepLinkTarget) -> Unit)? = null,
    val onExportReady: ((RedactedDiagnosticsExport) -> Unit)? = null,
)

/** 5-line Compose entry seam factory mirroring iOS `M4CScreenFactory`. */
object M4CScreenFactory {
    @Composable
    fun Render(
        route: M4CRoute,
        services: M4CServiceContainer,
        callbacks: M4CScreenCallbacks = M4CScreenCallbacks(),
        modifier: Modifier = Modifier,
    ) {
        when (route) {
            M4CRoute.SETTINGS -> SettingsScreen(
                service = services.settings,
                biometricAuthorizer = services.biometricAuthorizer,
                onNavigateBack = callbacks.onNavigateBack,
                onAppearanceApplied = callbacks.onAppearanceApplied,
                modifier = modifier,
            )
            M4CRoute.MACHINES -> MachinesScreen(
                service = services.machines,
                onNavigateBack = callbacks.onNavigateBack,
                onPairNewMachine = callbacks.onPairNewMachine,
                modifier = modifier,
            )
            M4CRoute.FLEET_CONTROL -> FleetControlScreen(
                service = services.fleetControl,
                onNavigateBack = callbacks.onNavigateBack,
                modifier = modifier,
            )
            M4CRoute.NOTIFICATIONS -> NotificationsScreen(
                service = services.notifications,
                onNavigateBack = callbacks.onNavigateBack,
                onOpenDeepLink = callbacks.onOpenDeepLink,
                modifier = modifier,
            )
            M4CRoute.DIAGNOSTICS -> DiagnosticsScreen(
                service = services.diagnostics,
                onNavigateBack = callbacks.onNavigateBack,
                onExportReady = callbacks.onExportReady,
                modifier = modifier,
            )
        }
    }
}
