package ai.trygoat.bridge.ui

import androidx.annotation.StringRes
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import ai.trygoat.bridge.R

interface SetupActions {
    fun openAppInfo()
    fun confirmAppInfo()
    fun openScreenControl()
    fun openNotificationAccess()
    fun openBatteryExemption()
    fun pasteCode()

    /** False when the text is not a pairing code. */
    fun enterCode(text: String): Boolean
}

private class StepText(@param:StringRes val title: Int, @param:StringRes val body: Int, @param:StringRes val button: Int)

private fun textFor(step: SetupStep) = when (step) {
    SetupStep.APP_INFO -> StepText(R.string.step_app_info, R.string.step_app_info_body, R.string.open_app_info)
    SetupStep.SCREEN_CONTROL -> StepText(R.string.step_screen, R.string.step_screen_body, R.string.open_settings)
    SetupStep.NOTIFICATIONS -> StepText(R.string.step_notifications, R.string.step_notifications_body, R.string.open_settings)
    SetupStep.BATTERY -> StepText(R.string.step_battery, R.string.step_battery_body, R.string.allow)
    SetupStep.PAIRING -> StepText(R.string.step_pairing, R.string.step_pairing_body, R.string.paste_code)
}

/** Five steps in a fixed order. Only the open one is raised and has a button. */
@Composable
fun OnboardingWizard(state: SetupState, codeError: Boolean, actions: SetupActions) {
    val current = state.current ?: return
    Text(
        stringResource(R.string.setup_title),
        style = MaterialTheme.typography.headlineMedium,
        modifier = Modifier.semantics { heading() },
    )
    Text(
        stringResource(R.string.setup_progress, current.ordinal + 1, SetupStep.entries.size),
        style = MaterialTheme.typography.bodyMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(top = 4.dp, bottom = 20.dp),
    )
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        for (step in SetupStep.entries) {
            if (step == current) CurrentStep(step, codeError, actions) else StepRow(step, state.isDone(step))
        }
    }
}

@Composable
private fun StepRow(step: SetupStep, done: Boolean) {
    val stateText = stringResource(if (done) R.string.step_done else R.string.step_next)
    Row(
        Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(horizontal = 16.dp).semantics(mergeDescendants = true) {
            stateDescription = stateText
        },
        verticalAlignment = Alignment.CenterVertically,
    ) {
        StepMark(step, done, isCurrent = false)
        Text(
            stringResource(textFor(step).title),
            style = MaterialTheme.typography.bodyLarge,
            color = if (done) MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.outline,
            modifier = Modifier.padding(start = 12.dp),
        )
    }
}

@Composable
private fun StepMark(step: SetupStep, done: Boolean, isCurrent: Boolean) {
    val background = if (isCurrent) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.surfaceVariant
    val ink = if (isCurrent) MaterialTheme.colorScheme.onPrimary else MaterialTheme.colorScheme.onSurfaceVariant
    Box(Modifier.size(28.dp).background(background, CircleShape), contentAlignment = Alignment.Center) {
        if (done) {
            Icon(painterResource(R.drawable.ic_check), contentDescription = null, tint = ink, modifier = Modifier.size(18.dp))
        } else {
            Text((step.ordinal + 1).toString(), style = MaterialTheme.typography.bodyMedium, color = ink)
        }
    }
}

@Composable
private fun CurrentStep(step: SetupStep, codeError: Boolean, actions: SetupActions) {
    val text = textFor(step)
    Surface(shape = RoundedCornerShape(20.dp), color = MaterialTheme.colorScheme.surface, shadowElevation = 1.dp) {
        Column(Modifier.fillMaxWidth().padding(16.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                StepMark(step, done = false, isCurrent = true)
                Text(
                    stringResource(text.title),
                    style = MaterialTheme.typography.titleMedium,
                    modifier = Modifier.padding(start = 12.dp),
                )
            }
            Text(
                stringResource(text.body),
                style = MaterialTheme.typography.bodyLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(top = 12.dp, bottom = 16.dp),
            )
            when (step) {
                SetupStep.APP_INFO -> {
                    PrimaryButton(stringResource(text.button), actions::openAppInfo)
                    QuietButton(stringResource(R.string.app_info_done), actions::confirmAppInfo)
                }
                SetupStep.SCREEN_CONTROL -> {
                    PrimaryButton(stringResource(text.button), actions::openScreenControl)
                    // Android offers the "Allow restricted settings" entry only after the switch was refused once.
                    QuietButton(stringResource(R.string.screen_refused), actions::openAppInfo)
                }
                SetupStep.NOTIFICATIONS -> PrimaryButton(stringResource(text.button), actions::openNotificationAccess)
                SetupStep.BATTERY -> PrimaryButton(stringResource(text.button), actions::openBatteryExemption)
                SetupStep.PAIRING -> PairingEntry(codeError, actions)
            }
        }
    }
}

@Composable
private fun PairingEntry(codeError: Boolean, actions: SetupActions) {
    var typed by remember { mutableStateOf("") }
    PrimaryButton(stringResource(R.string.paste_code), actions::pasteCode)
    OutlinedTextField(
        value = typed,
        onValueChange = { typed = it },
        label = { Text(stringResource(R.string.code_label)) },
        singleLine = true,
        isError = codeError,
        supportingText = if (codeError) ({ Text(stringResource(R.string.code_invalid)) }) else null,
        // Whoever has the code can connect, so it is hidden like a password.
        visualTransformation = PasswordVisualTransformation(),
        shape = RoundedCornerShape(12.dp),
        modifier = Modifier.fillMaxWidth().padding(top = 16.dp),
    )
    if (typed.isNotBlank()) {
        QuietButton(stringResource(R.string.use_code)) { if (actions.enterCode(typed)) typed = "" }
    }
}

