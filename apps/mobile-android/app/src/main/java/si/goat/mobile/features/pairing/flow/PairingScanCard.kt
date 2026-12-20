package si.goat.mobile.features.pairing.flow

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.ContentPaste
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.FlashlightOff
import androidx.compose.material.icons.rounded.FlashlightOn
import androidx.compose.material.icons.rounded.Keyboard
import androidx.compose.material.icons.rounded.QrCodeScanner
import androidx.compose.material.icons.rounded.Settings
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.RoundRect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathFillType
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** Mirrors RN `CameraPermissionState` (`PairingScanCard.tsx`). */
enum class CameraPermissionState {
    UNDETERMINED,
    GRANTED,
    DENIED,
    RESTRICTED,
}

private val ScanCardMinHeight = 240.dp
private val ScanReticleSize = 148.dp
private val ScanReticleTop = 28.dp
private val ScanReticleRadius = 26.dp

/**
 * Mirrors RN `NoAccountPairingNotes`:
 * Without an account there is no managed relay and no push: the phone reaches the machine over
 * Tailscale (or the same network), and alerts arrive only while GOAT is open.
 */
@Composable
fun NoAccountPairingNotes(
    hasAccount: Boolean,
    modifier: Modifier = Modifier,
) {
    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        PairingCaption(
            text = "To pair over Tailscale, turn on Tailscale on both this phone and the machine, signed in to the same tailnet.",
        )
        if (!hasAccount) {
            PairingCaption(
                text = "Without an account, this phone gets alerts only while GOAT is open on it.",
            )
        }
    }
}

/**
 * Mirrors RN `PairingScanCard` (`apps/mobile/src/features/connection/PairingScanCard.tsx`):
 * 1. Camera unavailable (or null [frameDecoder]) -> honest unavailable card + Paste / Manual pills.
 * 2. Camera permission denied or restricted -> inline recovery card + Open Settings / Paste / Manual.
 * 3. Live embedded [LiveQRScannerView] with cutout scrim, flashlight toggle, Cancel scan & Paste,
 *    or idle "Tap to scan" / "Scan QR code" card + Paste pairing link pill below.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun PairingScanCard(
    disabled: Boolean,
    cameraActive: Boolean,
    cameraAvailable: Boolean,
    cameraPermissionState: CameraPermissionState,
    pasting: Boolean = false,
    onScan: (rawText: String) -> Unit,
    onScanPress: () -> Unit,
    onCancelScan: () -> Unit,
    onOpenSettings: () -> Unit,
    onPasteLink: () -> Unit,
    onEnterManual: () -> Unit,
    frameDecoder: QrFrameDecoder? = null,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    var torchOn by remember { mutableStateOf(false) }
    var cameraRuntimeUnavailable by remember(cameraAvailable, frameDecoder) { mutableStateOf(false) }

    LaunchedEffect(cameraActive) {
        if (!cameraActive) torchOn = false
    }

    val effectiveTorchOn = torchOn && cameraActive
    val effectiveCameraAvailable = cameraAvailable && frameDecoder != null && !cameraRuntimeUnavailable
    val pasteLabel = if (pasting) "Reading clipboard…" else "Paste pairing link"

    // 1. Simulator or hardware without a camera (or unattached decoder): never show a dead black preview.
    if (!effectiveCameraAvailable) {
        PairingCard(
            bordered = true,
            contentPadding = PaddingValues(20.dp),
            verticalSpacing = 16.dp,
            modifier = modifier,
        ) {
            Row(
                horizontalArrangement = Arrangement.spacedBy(12.dp),
                verticalAlignment = Alignment.Top,
            ) {
                Box(
                    contentAlignment = Alignment.Center,
                    modifier = Modifier
                        .size(44.dp)
                        .clip(RoundedCornerShape(16.dp))
                        .background(colors.groupedCard),
                ) {
                    Icon(
                        imageVector = Icons.Rounded.QrCodeScanner,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(22.dp),
                    )
                }
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Text(
                        text = "Camera unavailable on this device",
                        style = PairingText.baseSemibold,
                        color = colors.foreground,
                    )
                    Text(
                        text = "Paste a pairing link copied from GOAT Desktop, or enter it manually below.",
                        style = PairingText.sm,
                        color = colors.foregroundMuted,
                    )
                }
            }
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                PairingPill(
                    label = pasteLabel,
                    icon = Icons.Rounded.ContentPaste,
                    tone = PairingPillTone.Primary,
                    enabled = !disabled && !pasting,
                    onClick = onPasteLink,
                )
                PairingPill(
                    label = "Enter link manually",
                    icon = Icons.Rounded.Keyboard,
                    tone = PairingPillTone.Secondary,
                    enabled = !disabled,
                    onClick = onEnterManual,
                )
            }
        }
        return
    }

    // 2. Camera permission denied or restricted by OS policy: inline recovery (no dead screen).
    if (cameraPermissionState == CameraPermissionState.DENIED ||
        cameraPermissionState == CameraPermissionState.RESTRICTED
    ) {
        val restricted = cameraPermissionState == CameraPermissionState.RESTRICTED
        PairingCard(
            bordered = true,
            contentPadding = PaddingValues(20.dp),
            verticalSpacing = 16.dp,
            modifier = modifier.semantics { liveRegion = LiveRegionMode.Polite },
        ) {
            Row(
                horizontalArrangement = Arrangement.spacedBy(12.dp),
                verticalAlignment = Alignment.Top,
            ) {
                Box(
                    contentAlignment = Alignment.Center,
                    modifier = Modifier
                        .size(44.dp)
                        .clip(RoundedCornerShape(16.dp))
                        .background(colors.groupedCard),
                ) {
                    Icon(
                        imageVector = Icons.Rounded.ErrorOutline,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(22.dp),
                    )
                }
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Text(
                        text = if (restricted) {
                            "Camera access is restricted"
                        } else {
                            "Camera access is turned off"
                        },
                        style = PairingText.baseSemibold,
                        color = colors.foreground,
                    )
                    Text(
                        text = if (restricted) {
                            "Camera access is restricted by device policy. Paste a pairing link copied from GOAT Desktop instead."
                        } else {
                            "Enable camera access in Settings to scan QR codes, or paste a pairing link instead."
                        },
                        style = PairingText.sm,
                        color = colors.foregroundMuted,
                    )
                }
            }
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (!restricted) {
                    PairingPill(
                        label = "Open Settings",
                        icon = Icons.Rounded.Settings,
                        tone = PairingPillTone.Primary,
                        onClick = onOpenSettings,
                    )
                }
                PairingPill(
                    label = pasteLabel,
                    icon = Icons.Rounded.ContentPaste,
                    tone = if (restricted) PairingPillTone.Primary else PairingPillTone.Secondary,
                    enabled = !disabled && !pasting,
                    onClick = onPasteLink,
                )
                PairingPill(
                    label = "Enter link manually",
                    icon = Icons.Rounded.Keyboard,
                    tone = PairingPillTone.Secondary,
                    enabled = !disabled,
                    onClick = onEnterManual,
                )
            }
        }
        return
    }

    // 3. Live camera scanner or ready-to-scan card + immediate 1-tap Paste action below.
    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        if (cameraActive && frameDecoder != null) {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = ScanCardMinHeight + 36.dp)
                    .clip(PairingCardShape)
                    .background(colors.card)
                    .border(BorderStroke(GoatTokens.BorderWidth, colors.border), PairingCardShape),
            ) {
                LiveQRScannerView(
                    active = true,
                    frameDecoder = frameDecoder,
                    torchOn = effectiveTorchOn,
                    onDecoded = onScan,
                    onUnavailable = { cameraRuntimeUnavailable = true },
                    modifier = Modifier.matchParentSize(),
                )
                FrostedCutoutOverlay(
                    cutoutTop = ScanReticleTop,
                    cutoutSize = ScanReticleSize,
                    cutoutRadius = ScanReticleRadius,
                    scrimColor = colors.screen.copy(alpha = 0.55f),
                    modifier = Modifier.matchParentSize(),
                )
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = ScanCardMinHeight + 36.dp),
                ) {
                    Column(
                        horizontalAlignment = Alignment.CenterHorizontally,
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(start = 16.dp, end = 16.dp, top = ScanReticleTop, bottom = 12.dp),
                    ) {
                        Box(
                            modifier = Modifier
                                .size(ScanReticleSize)
                                .border(
                                    BorderStroke(GoatTokens.BorderWidth, colors.border),
                                    RoundedCornerShape(ScanReticleRadius),
                                ),
                        )
                        Spacer(Modifier.height(12.dp))
                        Text(
                            text = "Point camera at the QR code on GOAT Desktop",
                            style = PairingText.sm,
                            color = colors.foreground,
                            textAlign = TextAlign.Center,
                        )
                    }
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(start = 16.dp, end = 16.dp, bottom = 16.dp),
                    ) {
                        PairingPill(
                            label = "Cancel scan",
                            icon = Icons.Rounded.Close,
                            tone = PairingPillTone.Secondary,
                            onClick = onCancelScan,
                        )
                        PairingPill(
                            label = if (effectiveTorchOn) "Turn off flashlight" else "Turn on flashlight",
                            icon = if (effectiveTorchOn) Icons.Rounded.FlashlightOff else Icons.Rounded.FlashlightOn,
                            tone = PairingPillTone.Secondary,
                            onClick = { torchOn = !torchOn },
                        )
                        PairingPill(
                            label = pasteLabel,
                            icon = Icons.Rounded.ContentPaste,
                            tone = PairingPillTone.Secondary,
                            enabled = !disabled && !pasting,
                            onClick = onPasteLink,
                        )
                    }
                }
            }
        } else {
            Column(
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(14.dp, Alignment.CenterVertically),
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = ScanCardMinHeight)
                    .clip(PairingCardShape)
                    .background(colors.card)
                    .border(BorderStroke(GoatTokens.BorderWidth, colors.border), PairingCardShape)
                    .clickable(
                        enabled = !disabled,
                        role = Role.Button,
                        onClickLabel = "Opens the camera to scan a pairing QR code from GOAT Desktop.",
                        onClick = onScanPress,
                    )
                    .semantics(mergeDescendants = true) {
                        contentDescription = "Scan QR code"
                    }
                    .padding(horizontal = 20.dp, vertical = 24.dp),
            ) {
                Column(
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterVertically),
                    modifier = Modifier
                        .defaultMinSize(minWidth = ScanReticleSize, minHeight = ScanReticleSize)
                        .clip(RoundedCornerShape(ScanReticleRadius))
                        .background(colors.groupedCard)
                        .border(
                            BorderStroke(GoatTokens.BorderWidth, colors.border),
                            RoundedCornerShape(ScanReticleRadius),
                        )
                        .padding(horizontal = 16.dp, vertical = 20.dp),
                ) {
                    Icon(
                        imageVector = Icons.Rounded.QrCodeScanner,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(44.dp),
                    )
                    Text(
                        text = "Tap to scan",
                        style = PairingText.smMedium,
                        color = colors.foregroundMuted,
                        textAlign = TextAlign.Center,
                    )
                }
                Text(
                    text = "Scan QR code",
                    style = PairingText.sm,
                    color = colors.foregroundMuted,
                    textAlign = TextAlign.Center,
                )
            }

            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 4.dp),
            ) {
                PairingPill(
                    label = pasteLabel,
                    icon = Icons.Rounded.ContentPaste,
                    tone = PairingPillTone.Secondary,
                    enabled = !disabled && !pasting,
                    onClick = onPasteLink,
                )
            }
        }
    }
}

/** Mirrors RN `FrostedCutout.tsx`: translucent scrim around a rounded-rect viewfinder cutout. */
@Composable
private fun FrostedCutoutOverlay(
    cutoutTop: Dp,
    cutoutSize: Dp,
    cutoutRadius: Dp,
    scrimColor: Color,
    modifier: Modifier = Modifier,
) {
    Canvas(modifier = modifier) {
        if (size.width <= 0f || size.height <= 0f) return@Canvas
        val holeSizePx = cutoutSize.toPx()
        val holeTopPx = cutoutTop.toPx()
        val holeLeftPx = (size.width - holeSizePx) / 2f
        val radiusPx = cutoutRadius.toPx().coerceAtMost(holeSizePx / 2f)

        val path = Path().apply {
            fillType = PathFillType.EvenOdd
            addRect(Rect(0f, 0f, size.width, size.height))
            addRoundRect(
                RoundRect(
                    left = holeLeftPx,
                    top = holeTopPx,
                    right = holeLeftPx + holeSizePx,
                    bottom = holeTopPx + holeSizePx,
                    cornerRadius = CornerRadius(radiusPx, radiusPx),
                ),
            )
        }
        drawPath(path = path, color = scrimColor)
    }
}
