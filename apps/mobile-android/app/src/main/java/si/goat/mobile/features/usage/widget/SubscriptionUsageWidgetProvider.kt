package si.goat.mobile.features.usage.widget

import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.BroadcastReceiver
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.res.ColorStateList
import android.content.res.Configuration
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.view.View
import android.widget.RemoteViews
import si.goat.mobile.BuildConfig
import si.goat.mobile.MainActivity
import si.goat.mobile.R
import java.time.ZoneId

/**
 * Android home-screen AppWidgetProvider for GOAT 2 Subscription Usage (U4-29).
 * Renders adaptive full/compact quota bars, handles stale/expired transitions without a running
 * app process, and attaches a fail-closed cold-start [PendingIntent] targeting [MainActivity].
 */
class SubscriptionUsageWidgetProvider : AppWidgetProvider() {

    override fun onUpdate(
        context: Context,
        appWidgetManager: AppWidgetManager,
        appWidgetIds: IntArray,
    ) {
        updateWidgets(
            context = context,
            appWidgetManager = appWidgetManager,
            appWidgetIds = appWidgetIds,
            nowEpochMs = System.currentTimeMillis(),
        )
    }

    override fun onAppWidgetOptionsChanged(
        context: Context,
        appWidgetManager: AppWidgetManager,
        appWidgetId: Int,
        newOptions: Bundle,
    ) {
        updateWidget(
            context = context,
            appWidgetManager = appWidgetManager,
            appWidgetId = appWidgetId,
            options = newOptions,
            nowEpochMs = System.currentTimeMillis(),
        )
    }

    override fun onDeleted(context: Context, appWidgetIds: IntArray) {
        super.onDeleted(context, appWidgetIds)
        if (!SubscriptionUsageWidgetStore.hasInstalledWidgets(context)) {
            SubscriptionUsageWidgetStore.cancelScheduledExpiry(context)
        }
    }

    override fun onDisabled(context: Context) {
        super.onDisabled(context)
        SubscriptionUsageWidgetStore.cancelScheduledExpiry(context)
    }

    companion object {

        /**
         * Hook for lane A1's per-flavor BuildConfig app-scheme field: once `BuildConfig.GOAT_APP_SCHEME`
         * (or equivalent) is added on trunk, replace this channel switch with that BuildConfig constant
         * so the widget deep link and MainActivity intent filter share one source of truth.
         */
        fun defaultWidgetAppScheme(channel: String = BuildConfig.GOAT_APP_CHANNEL): String =
            when (channel) {
                "production" -> "goat2"
                "devCutover" -> "goat2-dev"
                "dev" -> "goat2-native-dev"
                // RN's development identity (app/build.gradle.kts devCutover, lane A1's BuildConfig.APP_SCHEME).
                "devCutover" -> "goat2-dev"
                else -> "goat2-native"
            }

        fun defaultWidgetDeepLinkUrl(channel: String = BuildConfig.GOAT_APP_CHANNEL): String =
            "${defaultWidgetAppScheme(channel)}://settings/usage?tab=limits"

        fun requestUpdate(
            context: Context,
            nowEpochMs: Long = System.currentTimeMillis(),
        ) {
            val manager = runCatching { AppWidgetManager.getInstance(context) }.getOrNull() ?: return
            val component = ComponentName(context, SubscriptionUsageWidgetProvider::class.java)
            val widgetIds = runCatching { manager.getAppWidgetIds(component) }.getOrNull() ?: return
            if (widgetIds.isEmpty()) return
            updateWidgets(context, manager, widgetIds, nowEpochMs)
        }

        internal fun updateWidgets(
            context: Context,
            appWidgetManager: AppWidgetManager,
            appWidgetIds: IntArray,
            nowEpochMs: Long,
            zoneId: ZoneId = ZoneId.systemDefault(),
        ) {
            for (appWidgetId in appWidgetIds) {
                val options = runCatching { appWidgetManager.getAppWidgetOptions(appWidgetId) }.getOrNull()
                updateWidget(context, appWidgetManager, appWidgetId, options, nowEpochMs, zoneId)
            }
        }

        internal fun updateWidget(
            context: Context,
            appWidgetManager: AppWidgetManager,
            appWidgetId: Int,
            options: Bundle?,
            nowEpochMs: Long,
            zoneId: ZoneId = ZoneId.systemDefault(),
        ) {
            val snapshot = SubscriptionUsageWidgetStore.loadSnapshot(context)
                ?: SubscriptionUsageWidgetSnapshot.unpaired()
            val widthDp = options?.getInt(AppWidgetManager.OPTION_APPWIDGET_MIN_WIDTH)
                ?.takeIf { it > 0 }
                ?: DEFAULT_WIDGET_WIDTH_DP
            val heightDp = options?.getInt(AppWidgetManager.OPTION_APPWIDGET_MIN_HEIGHT)
                ?.takeIf { it > 0 }
                ?: DEFAULT_WIDGET_HEIGHT_DP
            val views = buildRemoteViews(
                context = context,
                snapshot = snapshot,
                widthDp = widthDp,
                heightDp = heightDp,
                nowEpochMs = nowEpochMs,
                zoneId = zoneId,
                appWidgetId = appWidgetId,
            )
            appWidgetManager.updateAppWidget(appWidgetId, views)
        }

        internal fun buildRemoteViews(
            context: Context,
            snapshot: SubscriptionUsageWidgetSnapshot,
            widthDp: Int = DEFAULT_WIDGET_WIDTH_DP,
            heightDp: Int = DEFAULT_WIDGET_HEIGHT_DP,
            nowEpochMs: Long,
            zoneId: ZoneId = ZoneId.systemDefault(),
            appWidgetId: Int = 0,
        ): RemoteViews {
            val plan = planWidgetRender(
                snapshot = snapshot,
                widthDp = widthDp,
                heightDp = heightDp,
                nowEpochMs = nowEpochMs,
                zoneId = zoneId,
            )

            val isDarkSurface = (context.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK) ==
                Configuration.UI_MODE_NIGHT_YES
            val palette = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                snapshot.theme?.resolvePalette(isDarkSurface)
            } else {
                null
            }
            val surfaceColor = parseWidgetHexColor(palette?.background)
                ?: context.getColor(R.color.widget_surface)
            val primaryInk = parseWidgetHexColor(palette?.foreground)
                ?: context.getColor(R.color.widget_ink_primary)
            val mutedInk = parseWidgetHexColor(palette?.secondary)
                ?: context.getColor(R.color.widget_ink_muted)
            val accentInk = parseWidgetHexColor(palette?.accent)
            val trackInk = parseWidgetHexColor(palette?.track)
            val dangerInk = parseWidgetHexColor(palette?.danger)
                ?: context.getColor(R.color.widget_ink_danger)

            val views = RemoteViews(context.packageName, R.layout.widget_subscription_usage)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && (palette != null || isDarkSurface)) {
                views.setColorStateList(
                    R.id.widget_root,
                    "setBackgroundTintList",
                    ColorStateList.valueOf(surfaceColor),
                )
            }

            views.removeAllViews(R.id.widget_rows_container)
            for (row in plan.rows) {
                when (row) {
                    is WidgetRenderRow.WindowRow -> {
                        val rowViews = RemoteViews(
                            context.packageName,
                            R.layout.widget_subscription_usage_row,
                        )
                        rowViews.setTextViewText(R.id.widget_row_header, row.headerText)
                        rowViews.setTextColor(
                            R.id.widget_row_header,
                            if (row.isLowRemaining) dangerInk else primaryInk,
                        )
                        val progress = row.window.remaining.coerceIn(0, 100)
                        if (row.isLowRemaining) {
                            rowViews.setViewVisibility(R.id.widget_row_progress_normal, View.GONE)
                            rowViews.setViewVisibility(R.id.widget_row_progress_danger, View.VISIBLE)
                            rowViews.setProgressBar(R.id.widget_row_progress_danger, 100, progress, false)
                            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && palette != null) {
                                rowViews.setColorStateList(
                                    R.id.widget_row_progress_danger,
                                    "setProgressTintList",
                                    ColorStateList.valueOf(dangerInk),
                                )
                                trackInk?.let { track ->
                                    rowViews.setColorStateList(
                                        R.id.widget_row_progress_danger,
                                        "setProgressBackgroundTintList",
                                        ColorStateList.valueOf(track),
                                    )
                                }
                            }
                        } else {
                            rowViews.setViewVisibility(R.id.widget_row_progress_normal, View.VISIBLE)
                            rowViews.setViewVisibility(R.id.widget_row_progress_danger, View.GONE)
                            rowViews.setProgressBar(R.id.widget_row_progress_normal, 100, progress, false)
                            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && palette != null) {
                                accentInk?.let { accent ->
                                    rowViews.setColorStateList(
                                        R.id.widget_row_progress_normal,
                                        "setProgressTintList",
                                        ColorStateList.valueOf(accent),
                                    )
                                }
                                trackInk?.let { track ->
                                    rowViews.setColorStateList(
                                        R.id.widget_row_progress_normal,
                                        "setProgressBackgroundTintList",
                                        ColorStateList.valueOf(track),
                                    )
                                }
                            }
                        }
                        if (row.showAccountBreakdown && row.window.accounts.isNotEmpty()) {
                            rowViews.setViewVisibility(R.id.widget_row_accounts, View.VISIBLE)
                            rowViews.setTextViewText(R.id.widget_row_accounts, row.accountSummaryText())
                            rowViews.setTextColor(R.id.widget_row_accounts, mutedInk)
                        } else {
                            rowViews.setViewVisibility(R.id.widget_row_accounts, View.GONE)
                        }
                        if (row.showResetLine) {
                            rowViews.setViewVisibility(R.id.widget_row_reset, View.VISIBLE)
                            rowViews.setTextViewText(R.id.widget_row_reset, row.window.reset)
                            rowViews.setTextColor(R.id.widget_row_reset, mutedInk)
                        } else {
                            rowViews.setViewVisibility(R.id.widget_row_reset, View.GONE)
                        }
                        views.addView(R.id.widget_rows_container, rowViews)
                    }

                    is WidgetRenderRow.MessageRow -> {
                        val messageViews = RemoteViews(
                            context.packageName,
                            R.layout.widget_subscription_usage_message_row,
                        )
                        messageViews.setTextViewText(R.id.widget_message_text, row.text)
                        messageViews.setTextColor(R.id.widget_message_text, mutedInk)
                        views.addView(R.id.widget_rows_container, messageViews)
                    }
                }
            }

            plan.overflowText?.let { overflow ->
                val overflowViews = RemoteViews(
                    context.packageName,
                    R.layout.widget_subscription_usage_message_row,
                )
                overflowViews.setTextViewText(R.id.widget_message_text, overflow)
                overflowViews.setTextColor(R.id.widget_message_text, mutedInk)
                views.addView(R.id.widget_rows_container, overflowViews)
            }

            views.setTextViewText(R.id.widget_footer, plan.footerText)
            views.setTextColor(R.id.widget_footer, mutedInk)

            val launchIntent = buildLaunchIntent(context, plan.deepLinkUrl)
            val clickPendingIntent = PendingIntent.getActivity(
                context,
                appWidgetId,
                launchIntent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )
            views.setOnClickPendingIntent(R.id.widget_root, clickPendingIntent)
            return views
        }

        internal fun buildLaunchIntent(context: Context, rawUrl: String?): Intent {
            val sanitized = sanitizeWidgetDeepLink(rawUrl)
            return if (sanitized.isNotEmpty()) {
                Intent(Intent.ACTION_VIEW, Uri.parse(sanitized)).apply {
                    setClass(context, MainActivity::class.java)
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP)
                }
            } else {
                Intent(context, MainActivity::class.java).apply {
                    action = Intent.ACTION_MAIN
                    addCategory(Intent.CATEGORY_LAUNCHER)
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP)
                }
            }
        }
    }
}

/**
 * Re-renders installed Subscription Usage widgets when a cached snapshot hits its 15-minute
 * freshness or upcoming-reset deadline, and reschedules remaining deadlines after device reboot
 * or app upgrade.
 */
class SubscriptionUsageExpiryReceiver : BroadcastReceiver() {

    override fun onReceive(context: Context, intent: Intent?) {
        handleEvent(context, intent?.action, System.currentTimeMillis())
    }

    internal fun handleEvent(context: Context, action: String?, nowEpochMs: Long): Long? {
        if (
            action != ACTION_SUBSCRIPTION_USAGE_WIDGET_EXPIRE &&
            action != Intent.ACTION_BOOT_COMPLETED &&
            action != Intent.ACTION_MY_PACKAGE_REPLACED
        ) {
            return null
        }
        SubscriptionUsageWidgetProvider.requestUpdate(context, nowEpochMs)
        return SubscriptionUsageWidgetStore.rescheduleRemainingExpiries(context, nowEpochMs)
    }
}
