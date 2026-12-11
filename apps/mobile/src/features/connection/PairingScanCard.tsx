import { CameraView } from "expo-camera";
import { useState } from "react";
import { Pressable, StyleSheet, View } from "react-native";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { FrostedCutout } from "../../components/ui/FrostedCutout";
import { useSafeGT } from "../../i18n/safeGT";
import { cn } from "../../lib/cn";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";

export type CameraPermissionState = "undetermined" | "granted" | "denied" | "restricted";

const SCAN_CARD_MIN_HEIGHT = 240;
const SCAN_RETICLE_SIZE = 148;
const SCAN_RETICLE_TOP = 28;
const SCAN_RETICLE_RADIUS = 26;

/**
 * Without an account there is no managed relay and no push: the phone reaches the machine over
 * Tailscale (or the same network), and alerts arrive only while GOAT is open.
 */
export function NoAccountPairingNotes(props: { readonly hasAccount: boolean }) {
  const gt = useSafeGT();
  return (
    <>
      <Text className="px-4 text-sm leading-normal text-foreground-muted">
        {gt(
          "To pair over Tailscale, turn on Tailscale on both this phone and the machine, signed in to the same tailnet.",
        )}
      </Text>
      {!props.hasAccount ? (
        <Text className="px-4 text-sm leading-normal text-foreground-muted">
          {gt("Without an account, this phone gets alerts only while GOAT is open on it.")}
        </Text>
      ) : null}
    </>
  );
}

function ScanActionPill(props: {
  readonly label: string;
  readonly icon?:
    | "doc.on.clipboard"
    | "flashlight.off.fill"
    | "flashlight.on.fill"
    | "gearshape"
    | "keyboard"
    | "xmark";
  readonly tone?: "primary" | "secondary";
  readonly disabled?: boolean;
  readonly onPress: () => void;
}) {
  const primary = props.tone === "primary";
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={props.label}
      disabled={props.disabled}
      onPress={props.onPress}
      className={cn(
        "min-h-11 flex-row items-center justify-center gap-2 rounded-full px-4 py-2.5 active:opacity-70",
        primary ? "bg-foreground" : "bg-subtle-strong",
        props.disabled ? "opacity-50" : undefined,
      )}
    >
      {props.icon ? (
        <SymbolView
          name={props.icon}
          size={15}
          tintColorClassName={primary ? "accent-screen" : "accent-foreground"}
          type="monochrome"
        />
      ) : null}
      <Text
        className={cn(
          "text-sm font-goat-medium",
          primary ? "text-screen" : "text-foreground",
        )}
      >
        {props.label}
      </Text>
    </Pressable>
  );
}

export interface PairingScanCardProps {
  readonly disabled: boolean;
  readonly cameraActive: boolean;
  readonly cameraAvailable: boolean;
  readonly cameraPermissionState: CameraPermissionState;
  readonly pasting?: boolean;
  readonly onScan: (result: { readonly data: string }) => void;
  readonly onScanPress: () => void;
  readonly onCancelScan: () => void;
  readonly onOpenSettings: () => void;
  readonly onPasteLink: () => void;
  readonly onEnterManual: () => void;
}

export function PairingScanCard(props: PairingScanCardProps) {
  const gt = useSafeGT();
  const light = useAppearancePreferences().themeAppearance === "light";
  // A QR code on a dim monitor or in a dark room needs light; the torch goes off with the camera.
  const [torchOn, setTorchOn] = useState(false);
  if (torchOn && !props.cameraActive) setTorchOn(false);

  // 1. Simulator or hardware without a camera: never show a dead black preview.
  if (!props.cameraAvailable) {
    return (
      <View
        collapsable={false}
        className="gap-4 rounded-[26px] border border-border bg-grouped-card p-5 border-continuous"
      >
        <View collapsable={false} className="flex-row items-start gap-3">
          <View className="size-11 items-center justify-center rounded-2xl bg-card">
            <SymbolView
              name="qrcode.viewfinder"
              size={22}
              tintColorClassName="accent-icon-muted"
              type="monochrome"
            />
          </View>
          <View collapsable={false} className="min-w-0 flex-1 gap-1">
            <Text className="text-base font-goat-semibold text-foreground">
              {gt("Camera unavailable on this device")}
            </Text>
            <Text className="text-sm leading-normal text-foreground-muted">
              {gt(
                "Paste a pairing link copied from GOAT Desktop, or enter it manually below.",
              )}
            </Text>
          </View>
        </View>
        <View collapsable={false} className="flex-row flex-wrap gap-2">
          <ScanActionPill
            label={props.pasting ? gt("Reading clipboard…") : gt("Paste pairing link")}
            icon="doc.on.clipboard"
            tone="primary"
            disabled={props.disabled || props.pasting}
            onPress={props.onPasteLink}
          />
          <ScanActionPill
            label={gt("Enter link manually")}
            icon="keyboard"
            disabled={props.disabled}
            onPress={props.onEnterManual}
          />
        </View>
      </View>
    );
  }

  // 2. Camera permission denied or restricted by OS policy: inline recovery (no dead screen).
  if (props.cameraPermissionState === "denied" || props.cameraPermissionState === "restricted") {
    const restricted = props.cameraPermissionState === "restricted";
    return (
      <View
        collapsable={false}
        accessibilityLiveRegion="polite"
        className="gap-4 rounded-[26px] border border-border bg-grouped-card p-5 border-continuous"
      >
        <View collapsable={false} className="flex-row items-start gap-3">
          <View className="size-11 items-center justify-center rounded-2xl bg-card">
            <SymbolView
              name="exclamationmark.circle"
              size={22}
              tintColorClassName="accent-icon-muted"
              type="monochrome"
            />
          </View>
          <View collapsable={false} className="min-w-0 flex-1 gap-1">
            <Text className="text-base font-goat-semibold text-foreground">
              {restricted
                ? gt("Camera access is restricted")
                : gt("Camera access is turned off")}
            </Text>
            <Text className="text-sm leading-normal text-foreground-muted">
              {restricted
                ? gt(
                    "Camera access is restricted by device policy. Paste a pairing link copied from GOAT Desktop instead.",
                  )
                : gt(
                    "Enable camera access in Settings to scan QR codes, or paste a pairing link instead.",
                  )}
            </Text>
          </View>
        </View>
        <View collapsable={false} className="flex-row flex-wrap gap-2">
          {!restricted ? (
            <ScanActionPill
              label={gt("Open Settings")}
              icon="gearshape"
              tone="primary"
              onPress={props.onOpenSettings}
            />
          ) : null}
          <ScanActionPill
            label={props.pasting ? gt("Reading clipboard…") : gt("Paste pairing link")}
            icon="doc.on.clipboard"
            tone={restricted ? "primary" : "secondary"}
            disabled={props.disabled || props.pasting}
            onPress={props.onPasteLink}
          />
          <ScanActionPill
            label={gt("Enter link manually")}
            icon="keyboard"
            disabled={props.disabled}
            onPress={props.onEnterManual}
          />
        </View>
      </View>
    );
  }

  // 3. Live camera scanner or ready-to-scan card + immediate 1-tap Paste action below.
  return (
    <View collapsable={false} className="gap-3">
      {props.cameraActive ? (
        <View
          collapsable={false}
          accessible={false}
          className="overflow-hidden rounded-[26px] border border-border bg-grouped-card border-continuous"
          style={{ minHeight: SCAN_CARD_MIN_HEIGHT + 36 }}
        >
          <CameraView
            active
            accessibilityLabel={gt("QR code scanner active. Point camera at GOAT Desktop.")}
            barcodeScannerSettings={{ barcodeTypes: ["qr"] }}
            enableTorch={torchOn}
            onBarcodeScanned={props.onScan}
            style={StyleSheet.absoluteFill}
          />
          <FrostedCutout
            cutoutTop={SCAN_RETICLE_TOP}
            cutoutWidth={SCAN_RETICLE_SIZE}
            cutoutHeight={SCAN_RETICLE_SIZE}
            cutoutRadius={SCAN_RETICLE_RADIUS}
            appearance={light ? "light" : "dark"}
          />
          <View
            pointerEvents="none"
            className="items-center px-4 pb-3"
            style={{ paddingTop: SCAN_RETICLE_TOP }}
          >
            <View
              className="border border-border border-continuous"
              style={{
                borderRadius: SCAN_RETICLE_RADIUS,
                height: SCAN_RETICLE_SIZE,
                width: SCAN_RETICLE_SIZE,
              }}
            />
            <Text className="mt-3 text-center text-sm text-foreground">
              {gt("Point camera at the QR code on GOAT Desktop")}
            </Text>
          </View>
          <View collapsable={false} className="flex-row flex-wrap items-center justify-center gap-2 px-4 pb-4">
            <ScanActionPill
              label={gt("Cancel scan")}
              icon="xmark"
              onPress={props.onCancelScan}
            />
            <ScanActionPill
              label={torchOn ? gt("Turn off flashlight") : gt("Turn on flashlight")}
              icon={torchOn ? "flashlight.off.fill" : "flashlight.on.fill"}
              onPress={() => setTorchOn((current) => !current)}
            />
            <ScanActionPill
              label={props.pasting ? gt("Reading clipboard…") : gt("Paste pairing link")}
              icon="doc.on.clipboard"
              disabled={props.disabled || props.pasting}
              onPress={props.onPasteLink}
            />
          </View>
        </View>
      ) : (
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={gt("Scan QR code")}
          accessibilityHint={gt("Opens the camera to scan a pairing QR code from GOAT Desktop.")}
          disabled={props.disabled}
          onPress={props.onScanPress}
          className="items-center justify-center gap-3.5 rounded-[26px] border border-border bg-grouped-card px-5 py-6 border-continuous active:opacity-80"
          style={{ minHeight: SCAN_CARD_MIN_HEIGHT }}
        >
          <View
            className="items-center justify-center gap-2 border border-border bg-card px-4 py-5 border-continuous"
            style={{
              borderRadius: SCAN_RETICLE_RADIUS,
              minHeight: SCAN_RETICLE_SIZE,
              minWidth: SCAN_RETICLE_SIZE,
            }}
          >
            <SymbolView
              name="qrcode.viewfinder"
              size={44}
              tintColorClassName="accent-icon-muted"
              type="monochrome"
              weight="light"
            />
            <Text className="text-center font-goat-medium text-sm text-foreground-secondary">
              {gt("Tap to scan")}
            </Text>
          </View>
          <Text className="text-center text-sm text-foreground-muted">
            {gt("Scan QR code")}
          </Text>
        </Pressable>
      )}

      {!props.cameraActive ? (
        <View collapsable={false} className="flex-row flex-wrap items-center gap-2 px-1">
          <ScanActionPill
            label={props.pasting ? gt("Reading clipboard…") : gt("Paste pairing link")}
            icon="doc.on.clipboard"
            disabled={props.disabled || props.pasting}
            onPress={props.onPasteLink}
          />
        </View>
      ) : null}
    </View>
  );
}
