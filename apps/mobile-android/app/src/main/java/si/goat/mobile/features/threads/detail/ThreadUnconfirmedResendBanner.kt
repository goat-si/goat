package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.components.GoatPillButton
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import java.util.Locale

internal data class UnconfirmedResendCopy(
    val title: String,
    val fallbackSummary: String,
    val resendLabel: String,
    val resendingLabel: String,
    val dropLabel: String,
    val droppingLabel: String,
    val moreCountFormat: (Int) -> String,
)

internal fun unconfirmedResendCopy(locale: Locale): UnconfirmedResendCopy =
    if (locale.language.equals("ko", ignoreCase = true)) {
        UnconfirmedResendCopy(
            title = "확인되지 않은 메시지",
            fallbackSummary = "이전 메시지가 에이전트에 전달되었는지 확인되지 않았습니다. 제공자를 전환하기 전에 다시 보내거나 버려주세요.",
            resendLabel = "다시 보내기",
            resendingLabel = "다시 보내는 중…",
            dropLabel = "버리기",
            droppingLabel = "버리는 중…",
            moreCountFormat = { extra -> "외 ${extra}건의 메시지" },
        )
    } else {
        UnconfirmedResendCopy(
            title = "Unconfirmed message",
            fallbackSummary = "Not sure this message reached the agent. Resend or drop it before switching providers.",
            resendLabel = "Resend",
            resendingLabel = "Resending…",
            dropLabel = "Drop",
            droppingLabel = "Dropping…",
            moreCountFormat = { extra -> "+$extra more" },
        )
    }

internal const val RESEND_BANNER_TEST_TAG = "thread_unconfirmed_resend_banner"
internal const val RESEND_BUTTON_TEST_TAG = "thread_unconfirmed_resend_btn"
internal const val DROP_BUTTON_TEST_TAG = "thread_unconfirmed_drop_btn"

/** Which action button on [ThreadUnconfirmedResendBanner] is currently in-flight. */
enum class ThreadResendInFlightAction { RESEND, DROP }

/**
 * Light/Dark Recessed Precision card rendered right above the composer whenever a thread has
 * `heldInputs` or an open `RequestKind::Resend` hold, unblocking provider switching.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun ThreadUnconfirmedResendBanner(
    request: ThreadPendingResendRequest,
    canOperateThread: Boolean,
    responding: Boolean,
    inFlightAction: ThreadResendInFlightAction? = null,
    onResend: () -> Unit,
    onDrop: () -> Unit,
    errorMessage: String? = null,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val config = LocalConfiguration.current
    val locale = if (config.locales.size() > 0) config.locales[0] else Locale.getDefault()
    val copy = unconfirmedResendCopy(locale)
    val enabled = canOperateThread && request.canRespond && !responding

    Surface(
        shape = RoundedCornerShape(16.dp),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.warningBorder),
        tonalElevation = 0.dp,
        shadowElevation = 0.dp,
        modifier = modifier
            .fillMaxWidth()
            .testTag(RESEND_BANNER_TEST_TAG),
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Icon(
                    imageVector = Icons.Outlined.ErrorOutline,
                    contentDescription = null,
                    tint = colors.warning,
                    modifier = Modifier.size(16.dp),
                )
                Text(
                    text = copy.title,
                    style = PendingBodyStyle.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                    modifier = Modifier.semantics { heading() },
                )
            }

            Text(
                text = ComposerContextDisplay.forReading(request.summary).trim().ifEmpty { copy.fallbackSummary },
                style = PendingNoteStyle,
                color = colors.foregroundMuted,
            )

            val previewTexts = request.heldInputs.mapNotNull { ComposerContextDisplay.forReading(it.text).trim().takeIf { t -> t.isNotEmpty() } }
            if (previewTexts.isNotEmpty()) {
                Surface(
                    shape = RoundedCornerShape(10.dp),
                    color = colors.secondarySurface,
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    tonalElevation = 0.dp,
                    shadowElevation = 0.dp,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Column(
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp),
                        verticalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        Text(
                            text = previewTexts.first(),
                            style = PendingNoteStyle,
                            color = colors.foreground,
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis,
                        )
                        if (previewTexts.size > 1) {
                            Text(
                                text = copy.moreCountFormat(previewTexts.size - 1),
                                style = PendingNoteStyle,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                }
            }

            val resending = responding && (inFlightAction == ThreadResendInFlightAction.RESEND || inFlightAction == null)
            val dropping = responding && inFlightAction == ThreadResendInFlightAction.DROP
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                GoatPrimaryButton(
                    text = if (resending) copy.resendingLabel else copy.resendLabel,
                    enabled = enabled,
                    onClick = onResend,
                    modifier = Modifier.testTag(RESEND_BUTTON_TEST_TAG),
                )
                GoatPillButton(
                    text = if (dropping) copy.droppingLabel else copy.dropLabel,
                    enabled = enabled,
                    onClick = onDrop,
                    modifier = Modifier.testTag(DROP_BUTTON_TEST_TAG),
                )
            }

            if (!errorMessage.isNullOrBlank()) {
                Text(
                    text = errorMessage,
                    style = PendingNoteStyle,
                    color = colors.danger,
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                )
            }
        }
    }
}
