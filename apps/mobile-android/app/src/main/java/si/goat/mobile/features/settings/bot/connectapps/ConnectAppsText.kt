package si.goat.mobile.features.settings.bot.connectapps

import androidx.annotation.StringRes
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.features.settings.bot.ConnectorAccount

/** What each app lets a bot do, in one plain line. The computer's own text is English and names protocols, so it is never shown. */
@get:StringRes
internal val ConnectApp.descriptionRes: Int
    get() = when (id) {
        "gmail" -> R.string.connect_apps_about_gmail
        "google-calendar" -> R.string.connect_apps_about_calendar
        "google-drive" -> R.string.connect_apps_about_drive
        "google-docs" -> R.string.connect_apps_about_docs
        "google-sheets" -> R.string.connect_apps_about_sheets
        "google-slides" -> R.string.connect_apps_about_slides
        "notion" -> R.string.connect_apps_about_notion
        "linear" -> R.string.connect_apps_about_linear
        "figma" -> R.string.connect_apps_about_figma
        "sentry" -> R.string.connect_apps_about_sentry
        "supabase" -> R.string.connect_apps_about_supabase
        "cloudflare" -> R.string.connect_apps_about_cloudflare
        "github" -> R.string.connect_apps_about_github
        "slack" -> R.string.connect_apps_about_slack
        "discord" -> R.string.connect_apps_about_discord
        "telegram" -> R.string.connect_apps_about_telegram
        "apple-apps" -> R.string.connect_apps_about_apple
        else -> if (custom) R.string.connect_apps_about_custom else R.string.connect_apps_about_other
    }

@get:StringRes
internal val ConnectAppAction.labelRes: Int
    get() = when (this) {
        ConnectAppAction.CONNECT -> R.string.connect_apps_action_connect
        ConnectAppAction.SIGN_IN -> R.string.connect_apps_action_sign_in
        ConnectAppAction.SET_UP -> R.string.connect_apps_action_set_up
        ConnectAppAction.CONNECTING -> R.string.connect_apps_action_connecting
        ConnectAppAction.MANAGE -> R.string.connect_apps_action_connected
        ConnectAppAction.SIGN_IN_AGAIN -> R.string.connect_apps_action_sign_in_again
        ConnectAppAction.RETRY -> R.string.connect_apps_action_retry
        ConnectAppAction.REVIEW -> R.string.connect_apps_action_review
        ConnectAppAction.ADD_ON_COMPUTER -> R.string.connect_apps_action_add_on_computer
        ConnectAppAction.UNAVAILABLE -> R.string.connect_apps_action_unavailable
    }

@get:StringRes
internal val ConnectAppTopic.labelRes: Int
    get() = when (this) {
        ConnectAppTopic.PRODUCTIVITY -> R.string.connect_apps_topic_productivity
        ConnectAppTopic.COMMUNICATION -> R.string.connect_apps_topic_communication
        ConnectAppTopic.DEVELOPER -> R.string.connect_apps_topic_developer
        ConnectAppTopic.DESIGN -> R.string.connect_apps_topic_design
        ConnectAppTopic.DEVICE -> R.string.connect_apps_topic_device
    }

@get:StringRes
internal val ConnectApp.stateRes: Int
    get() = if (action == ConnectAppAction.UNAVAILABLE) R.string.connect_apps_state_unavailable else when (state) {
        ConnectAppState.CONNECTED -> if (reconfirm) R.string.connect_apps_state_reconfirm else R.string.connect_apps_state_connected
        ConnectAppState.NOT_CONNECTED -> if (turnedOff) R.string.connect_apps_state_off else R.string.connect_apps_state_not_connected
        ConnectAppState.CONNECTING -> R.string.connect_apps_state_connecting
        ConnectAppState.SIGN_IN_AGAIN -> R.string.connect_apps_state_sign_in_again
        ConnectAppState.FAILED -> R.string.connect_apps_state_failed
        ConnectAppState.CANCELLED -> R.string.connect_apps_state_cancelled
        ConnectAppState.PENDING_APPROVAL -> R.string.connect_apps_state_pending
        ConnectAppState.NEEDS_RECONSENT -> R.string.connect_apps_state_reconsent
    }

@StringRes
internal fun ConnectAppsSectionKind.titleRes(topic: ConnectAppTopic?): Int = when (this) {
    ConnectAppsSectionKind.ATTENTION -> R.string.connect_apps_section_attention
    ConnectAppsSectionKind.RECOMMENDED -> R.string.connect_apps_section_recommended
    ConnectAppsSectionKind.FEATURED -> R.string.connect_apps_section_featured
    ConnectAppsSectionKind.MORE -> R.string.connect_apps_section_more
    ConnectAppsSectionKind.TOPIC -> topic?.labelRes ?: R.string.connect_apps_topic_all
    ConnectAppsSectionKind.CONNECTED -> R.string.connect_apps_section_connected
    ConnectAppsSectionKind.RESULTS -> R.string.connect_apps_section_results
}

@Composable
internal fun ConnectAppsNotice.text(): String = when (kind) {
    ConnectAppsNoticeKind.SIGNED_IN -> stringResource(R.string.connect_apps_notice_signed_in)
    ConnectAppsNoticeKind.CANCELLED -> stringResource(R.string.connect_apps_notice_cancelled)
    ConnectAppsNoticeKind.SIGN_IN_FAILED -> stringResource(R.string.connect_apps_notice_failed)
    ConnectAppsNoticeKind.NO_BROWSER -> stringResource(R.string.connect_apps_notice_no_browser)
    ConnectAppsNoticeKind.NOT_STARTED_HERE -> stringResource(R.string.connect_apps_notice_not_started_here)
    ConnectAppsNoticeKind.NOT_CHANGED -> stringResource(R.string.connect_apps_notice_not_changed, appName.orEmpty())
    ConnectAppsNoticeKind.OFFLINE -> stringResource(R.string.connect_apps_notice_offline)
}

/**
 * The email when the computer knows it, else the name it was given. A name that only repeats the ID means the provider gave none, so it
 * is shown just to tell several accounts apart.
 */
@Composable
internal fun ConnectorAccount.shownName(amongOthers: Boolean): String =
    email ?: label.takeUnless { it.isBlank() || it == "default" || (it == id && !amongOthers) } ?: stringResource(R.string.connect_apps_account_unnamed)
