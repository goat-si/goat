package si.goat.mobile.designsystem.components

import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ProgressIndicatorDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState

/**
 * The spinner for everything on the home tabs. They stay composed under an open page and while another tab shows, and Material's
 * own spinner draws every frame there too. This one stands still, at the same size, until its screen is in front again.
 */
@Composable
fun GoatSpinner(
    modifier: Modifier = Modifier,
    color: Color = ProgressIndicatorDefaults.circularColor,
    strokeWidth: Dp = ProgressIndicatorDefaults.CircularStrokeWidth,
) {
    val state by LocalLifecycleOwner.current.lifecycle.currentStateAsState()
    if (state.isAtLeast(Lifecycle.State.RESUMED)) {
        CircularProgressIndicator(modifier = modifier, color = color, strokeWidth = strokeWidth)
    } else {
        CircularProgressIndicator(
            progress = { RESTING_ARC }, modifier = modifier, color = color, strokeWidth = strokeWidth,
            trackColor = Color.Transparent, gapSize = 0.dp,
        )
    }
}

private const val RESTING_ARC = 0.3f
