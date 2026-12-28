package si.goat.mobile.features.pairing.flow

import android.Manifest
import androidx.activity.compose.BackHandler
import androidx.compose.runtime.mutableIntStateOf
import si.goat.mobile.designsystem.components.requestFocusWhenShown
import si.goat.mobile.navigation.GoatBeforeRemove
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.layout.onPlaced
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import si.goat.mobile.BuildConfig
import si.goat.mobile.core.push.prepareAlertPermission
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.pairing.pairing.NotificationStatus
import si.goat.mobile.features.pairing.pairing.PairingHost
import si.goat.mobile.features.pairing.qr.LumaQrFrameDecoder
import si.goat.mobile.designsystem.components.LocalGoatHaptics
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.l10n.appCopy

/** Holds the page's [PairingRouteViewModel] in the route's ViewModel store, so rotation keeps the attempt. */
internal class PairingRouteHolder(host: PairingHost, penChannel: PenChannel, params: PairingRouteParams) : ViewModel() {
    val model = PairingRouteViewModel(
        host = host,
        penChannel = penChannel,
        params = params,
        allowDevPrefill = BuildConfig.DEBUG,
        scope = viewModelScope,
        cleanupScope = CLEANUP_SCOPE,
    ).also { it.start() }

    override fun onCleared() = model.onCleared()

    companion object {
        /** Cancels a pairing after its page is gone; the host call is short and fire-and-forget. */
        private val CLEANUP_SCOPE = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    }
}

/**
 * RN `ConnectionsNewRouteScreen`, drawn for the routes Pair and ConnectionsNew (form sheets) and
 * SettingsEnvironmentNew (the "Add Environment" settings page). [onClose] is RN `navigation.goBack()`.
 */
@Composable
fun PairingRouteScreen(
    host: PairingHost,
    penChannel: PenChannel,
    params: PairingRouteParams,
    /** Pair and ConnectionsNew are form sheets; SettingsEnvironmentNew is a settings card (Stack.tsx). */
    isFormSheet: Boolean,
    onClose: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val tr = appCopy()
    val context = LocalContext.current
    val holder: PairingRouteHolder = viewModel(
        factory = remember(host, penChannel) {
            object : ViewModelProvider.Factory {
                @Suppress("UNCHECKED_CAST")
                override fun <T : ViewModel> create(modelClass: Class<T>): T = PairingRouteHolder(host, penChannel, params) as T
            }
        },
    )
    val vm = holder.model
    LaunchedEffect(params) { vm.onRouteParams(params) }
    vm.qrApprovalLauncher = LocalQrApprovalLauncher.current

    val state by vm.state.collectAsStateWithLifecycle()
    val account by host.accountSession.collectAsStateWithLifecycle()
    val haptics = LocalGoatHaptics.current
    val scroll = rememberScrollState()
    val scope = rememberCoroutineScope()
    var accountCalls by remember { mutableIntStateOf(0) }
    fun callAccount(call: suspend () -> Unit) {
        scope.launch { accountCalls++; try { call() } finally { accountCalls-- } }
    }
    val currentOnClose by rememberUpdatedState(onClose)
    val cameraAvailable = remember { PairingPlatform.cameraAvailable(context) }
    val decoder = remember { LumaQrFrameDecoder() }
    var cameraRefused by rememberSaveable { mutableStateOf(false) }
    var cameraGranted by remember { mutableStateOf(PairingPlatform.cameraGranted(context)) }
    val linkFocus = remember { FocusRequester() }
    var revealsLinkField by remember { mutableStateOf(false) }

    val cameraLauncher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        cameraGranted = granted
        cameraRefused = !granted
        vm.onCameraPermissionResult(granted, canAskAgain = granted || PairingPlatform.cameraCanAskAgain(context))
    }
    val notificationLauncher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        // A refusal is an answer. The settings open only when the person taps the button again and Android no longer asks.
        vm.onNotificationStatus(if (granted) NotificationStatus.ENABLED else PairingPlatform.notificationStatus(context))
    }

    LaunchedEffect(vm) {
        for (effect in vm.effects) {
            when (effect) {
                is PairingEffect.Haptic -> if (effect.success) haptics.success() else haptics.error()
                PairingEffect.RequestCameraPermission -> if (cameraAvailable) cameraLauncher.launch(Manifest.permission.CAMERA)
                PairingEffect.OpenAppSettings -> PairingPlatform.openAppSettings(context)
                PairingEffect.RequestNotificationPermission -> Unit
                is PairingEffect.ClearClipboardIfText -> PairingPlatform.clearClipboardIfText(context, effect.text)
                PairingEffect.RevealTop -> scope.launch { scroll.animateScrollTo(0) }
                PairingEffect.RevealManual -> revealsLinkField = true
                PairingEffect.Leave -> currentOnClose()
            }
        }
    }

    // usePairingLifecycleGuards: coming back to the front re-reads camera access, notifications and machines.
    val lifecycleOwner = LocalLifecycleOwner.current
    DisposableEffect(lifecycleOwner) {
        vm.onNotificationStatus(PairingPlatform.notificationStatus(context))
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_RESUME) {
                val granted = PairingPlatform.cameraGranted(context)
                if (granted && !cameraGranted) vm.onCameraGrantedOnResume()
                cameraGranted = granted
                vm.onNotificationStatus(PairingPlatform.notificationStatus(context))
                vm.onForeground()
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }
    DisposableEffect(state.penPairingActive) {
        val unsubscribe = if (state.penPairingActive) PairingPlatform.subscribeNetworkPath(context, vm::onNetworkPath) else null
        if (!state.penPairingActive) vm.onNetworkPath(true)
        onDispose { unsubscribe?.invoke() }
    }
    // Back while a Pen pairing runs asks first (RN beforeRemove + hardwareBackPress).
    BackHandler(enabled = state.penPairingActive) { vm.requestLeave() }
    // A form sheet tapped or dragged away while a Pen pairing runs asks too (RN beforeRemove).
    GoatBeforeRemove { vm.requestLeave() }

    val permissionState = if (cameraGranted) {
        CameraPermissionState.GRANTED
    } else {
        PairingPlatform.cameraPermissionState(context, cameraRefused)
    }
    val busyForCard = state.isSubmitting || state.penPairingActive
    val isScanning = cameraAvailable && cameraGranted && !state.scanComplete && state.pairingReady && !busyForCard
    val isFirstConnection = state.isFirstConnection == true
    var isTypingLink by remember { mutableStateOf(false) }
    val room = rememberFirstConnectionRoom(
        isFirstConnection, state.isAtRest, isScanning, hasLink = state.incomingPenLink != null, scroll, isTypingLink,
    )
    val greeting = room.greeting.takeIf { isFirstConnection }
    val showsFace = greeting != null

    Column(modifier.fillMaxSize().background(GoatTheme.colors.screen)) {
        PairingPageHeader(
            title = tr(state.copy.title),
            // Back asks first while a Pen pairing runs, like the system Back (usePairingLifecycleGuards.ts).
            onBack = { if (!vm.requestLeave()) onClose() },
            bottomBorder = false,
            centered = isFormSheet,
            showsTitle = !showsFace,
            actions = if (state.advancedExpanded) {
                listOf(
                    PairingHeaderAction(
                        contentDescription = if (state.isSubmitting) tr("Connecting") else tr(state.copy.title),
                        enabled = !state.penLinkSubmitDisabled && !state.isSubmitting,
                        // The face says it when it is there.
                        loading = state.isSubmitting && !showsFace,
                        onClick = vm::onPenLinkSubmit,
                    ),
                )
            } else {
                emptyList()
            },
        )
        Column(
            Modifier
                .fillMaxWidth()
                .weight(1f)
                .onPlaced { room.page = it }
                .imePadding()
                .verticalScroll(scroll)
                .onPlaced { room.content = it }
                .padding(horizontal = 16.dp)
                .padding(top = 8.dp, bottom = 18.dp)
                .windowInsetsPadding(WindowInsets.navigationBars),
            verticalArrangement = Arrangement.spacedBy(26.dp),
        ) {
            if (greeting != null) FirstConnectionHero(state, isUsingPage = isScanning || isTypingLink, greeting)
            state.incomingPenLink?.let { incoming ->
                IncomingPenLinkCard(
                    machine = incoming.machine,
                    inspecting = incoming.inspecting,
                    valid = incoming.link is PenPairingDeepLink.Valid,
                    disabled = !state.pairingReady || busyForCard,
                    onConfirm = vm::onIncomingPenConfirm,
                    onCancel = vm::onIncomingPenCancel,
                )
            }
            if (state.displayedPenView != null || state.penError != null) {
                PairingViewCard(
                    view = state.displayedPenView,
                    error = state.penError,
                    identityState = state.penIdentityState,
                    codeInput = state.penCodeInput,
                    lastPairingCode = state.lastPairingCode,
                    confirmedMachine = state.confirmedPenMachine,
                    networkNotice = state.effectiveNetworkNotice,
                    isOffline = state.networkOffline,
                    notificationStatus = state.notificationStatus,
                    onChangeCodeInput = vm::onPenCodeInput,
                    onScanAgain = vm::onPenScanAgain,
                    onCancelPairing = vm::onPenCancel,
                    onDiscardPending = vm::onPenDiscardPending,
                    onResume = if (state.penResumeAvailable) vm::onPenResume else null,
                    onOpenSettings = { PairingPlatform.openAppSettings(context) },
                    onEnableNotifications = {
                        if (state.notificationStatus == NotificationStatus.UNDETERMINED && PairingPlatform.canAskForNotifications(context)) {
                            // This is the question, so the automatic one does not follow it.
                            prepareAlertPermission(context, automatic = false)
                            notificationLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
                        } else {
                            PairingPlatform.openAppSettings(context)
                        }
                    },
                    onDone = if (state.penDoneAvailable) vm::onPenDone else null,
                    showsSpinner = !showsFace,
                )
            }
            MobileAccountSignInCard(
                session = account,
                disabled = state.accountActionsDisabled,
                onContinueWithGoogle = { callAccount { host.beginAccountSignIn() } },
                onContinueSignIn = { callAccount { host.continueAccountSignIn() } },
                onCancelSignIn = { scope.launch { host.cancelAccountSignIn() } },
                onConnectMachine = { nodeId -> callAccount { host.connectAccountMachine(nodeId) } },
                onSignOut = { scope.launch { host.signOutAccount() } },
            )
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                PairingScanCard(
                    disabled = busyForCard || !state.pairingReady,
                    cameraActive = isScanning,
                    cameraAvailable = cameraAvailable,
                    cameraPermissionState = permissionState,
                    pasting = state.pastingClipboard,
                    onScan = vm::onQrScanned,
                    onScanPress = vm::onScanPress,
                    onCancelScan = vm::onCancelScan,
                    onOpenSettings = { PairingPlatform.openAppSettings(context) },
                    onPasteLink = { vm.onPasteRequested { PairingPlatform.readClipboard(context) } },
                    onEnterManual = vm::onEnterManual,
                    frameDecoder = decoder,
                    cardModifier = Modifier.onPlaced { room.scanCard = it },
                )
                PairingCaption(tr(state.copy.scanHint))
                if (cameraAvailable) {
                    PairingCaption(tr("Camera access is only requested when you tap the scanner to read a pairing QR code."))
                }
                NoAccountPairingNotes(hasAccount = state.hasAccount)
            }
            if (accountCalls == 0) FirstConnectionOptions(state, account)
            PairedPenMachinesSection(
                machines = state.listedPenMachines,
                loading = state.penMachinesLoading,
                error = state.penMachinesError,
                retrying = state.penRetryingIdentity,
                onRetryIdentity = vm::onRetryPenIdentity,
            )
            state.diagnosis?.let { diagnosis ->
                PairingDiagnosticsCard(diagnosis, state.penError ?: state.errorMessage ?: tr("Failed to pair with the environment."))
            }
            state.errorMessage?.let { message ->
                PairingCaption(
                    text = localizedPairingFailure(message),
                    color = GoatTheme.colors.danger,
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                )
            }
            Box(Modifier.onFocusChanged { isTypingLink = it.hasFocus }) { PairingManualSection(
                expanded = state.advancedExpanded,
                onToggleExpanded = vm::onToggleAdvanced,
                penLinkInput = state.penLinkInput,
                onChangePenLink = vm::onPenLinkChange,
                onSubmitPenLink = vm::onPenLinkSubmit,
                penSubmitDisabled = state.penLinkSubmitDisabled,
                onFocusPenInput = { scope.launch { scroll.animateScrollTo(scroll.maxValue) } },
                penInputFocus = linkFocus,
            ) }
        }
    }
    // Below the section, so its field is on the page when this runs. The end of the page is known after the next frame.
    LaunchedEffect(revealsLinkField, state.advancedExpanded) {
        if (!revealsLinkField || !state.advancedExpanded) return@LaunchedEffect
        linkFocus.requestFocusWhenShown()
        withFrameNanos { }
        scope.launch { scroll.animateScrollTo(scroll.maxValue) }
        revealsLinkField = false
    }
    PairingDialogs(
        dialog = state.dialog,
        onDismiss = vm::onDialogDismiss,
        onConfirmRemoveOldHub = vm::onConfirmRemoveOldHub,
        onOpenSettings = {
            vm.onDialogDismiss()
            PairingPlatform.openAppSettings(context)
        },
        onConfirmCancelPairing = vm::onConfirmCancelPairing,
        onConfirmNewKeys = vm::onConfirmNewKeys,
    )
}
