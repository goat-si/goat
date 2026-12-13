import { useWebT } from "~/device/webI18n";
import type { DeviceHubAccess } from "@goat2/client-runtime/device/hub-access";
import type { DevicePermission, DeviceSummary, DeviceTextSize } from "@goat2/contracts";
import { ChevronDownIcon as ChevronDown, XIcon as X } from "~/components/solar";
import { useState } from "react";
import { useAtomValue } from "@effect/atom-react";

import { Button } from "~/components/ui/button";
import { Collapsible, CollapsiblePanel, CollapsibleTrigger } from "~/components/ui/collapsible";
import { Input } from "~/components/ui/input";
import {
  Select,
  SelectItem,
  SelectPopup,
  SelectTrigger,
  SelectValue,
} from "~/components/ui/select";
import { Spinner } from "~/components/ui/spinner";
import { Switch } from "~/components/ui/switch";
import { Toggle, ToggleGroup } from "~/components/ui/toggle-group";
import { cn } from "~/lib/utils";
import type { DeviceControls } from "./useDeviceControls";
import { deviceEventLogAtom } from "./deviceHubAtoms";
import { useImeSafeFormProps } from "../../ui-state/imeForm.ts";

export function DeviceToolsPanel(props: {
  readonly controls: DeviceControls;
  readonly hostDiagnostics: string | undefined;
  readonly device: DeviceSummary;
  readonly access: DeviceHubAccess | null;
  readonly axOverlay: boolean;
  readonly onAxOverlayChange: (enabled: boolean) => void;
  readonly onClose: () => void;
  readonly className?: string;
}) {
  const t = useWebT();
  const TEXT_SIZES: ReadonlyArray<{ value: DeviceTextSize; label: string }> = [
    { value: "small", label: t("deviceUi.tools.textSize.small") },
    { value: "default", label: t("deviceUi.tools.textSize.default") },
    { value: "large", label: t("deviceUi.tools.textSize.large") },
    { value: "extra-large", label: t("deviceUi.tools.textSize.extraLarge") },
  ];

  const COLOR_FILTERS = [
    { value: "none", label: t("deviceUi.tools.colorFilter.none") },
    { value: "grayscale", label: t("deviceUi.tools.colorFilter.grayscale") },
    { value: "red-green", label: t("deviceUi.tools.colorFilter.protanopia") },
    { value: "green-red", label: t("deviceUi.tools.colorFilter.deuteranopia") },
    { value: "blue-yellow", label: t("deviceUi.tools.colorFilter.tritanopia") },
  ] as const;

  const ORIENTATIONS = [
    { value: "portrait", label: t("deviceUi.tools.orientation.portrait") },
    { value: "landscape_left", label: t("deviceUi.tools.orientation.landscapeLeft") },
    { value: "portrait_upside_down", label: t("deviceUi.tools.orientation.upsideDown") },
    { value: "landscape_right", label: t("deviceUi.tools.orientation.landscapeRight") },
  ] as const;

  const IOS_PERMISSIONS: ReadonlyArray<{ value: DevicePermission; label: string }> = [
    { value: "camera", label: t("deviceUi.tools.permission.camera") },
    { value: "microphone", label: t("deviceUi.tools.permission.microphone") },
    { value: "photos", label: t("deviceUi.tools.permission.photos") },
    { value: "contacts", label: t("deviceUi.tools.permission.contacts") },
    { value: "calendar", label: t("deviceUi.tools.permission.calendar") },
    { value: "reminders", label: t("deviceUi.tools.permission.reminders") },
    { value: "location", label: t("deviceUi.tools.location.title") },
    { value: "notifications", label: t("deviceUi.tools.permission.notifications") },
    { value: "motion", label: t("deviceUi.tools.permission.motion") },
    { value: "media-library", label: t("deviceUi.tools.permission.mediaLibrary") },
    { value: "faceid", label: t("deviceUi.tools.permission.faceId") },
  ];

  const ANDROID_PERMISSIONS: ReadonlyArray<{ value: DevicePermission; label: string }> = [
    { value: "camera", label: t("deviceUi.tools.permission.camera") },
    { value: "microphone", label: t("deviceUi.tools.permission.microphone") },
    { value: "photos", label: t("deviceUi.tools.permission.photos") },
    { value: "contacts", label: t("deviceUi.tools.permission.contacts") },
    { value: "calendar", label: t("deviceUi.tools.permission.calendar") },
    { value: "location", label: t("deviceUi.tools.location.title") },
    { value: "notifications", label: t("deviceUi.tools.permission.notifications") },
    { value: "motion", label: t("deviceUi.tools.permission.physicalActivity") },
  ];

  const { device, controls } = props;
  const { detail, pending, error, foregroundApp, disabled, act } = controls;
  const settings = detail?.settings;
  const isIos = device.platform === "ios";

  return (
    <div
      className={cn("flex min-h-0 flex-col border-border bg-background text-sm", props.className)}
    >
      <div className="flex h-9 shrink-0 items-center gap-2 border-b px-3">
        <span className="font-medium">{t("deviceUi.tools.title")}</span>
        {pending ? <Spinner size="sm" /> : null}
        <Button
          size="icon-xs"
          variant="ghost-muted"
          aria-label={t("deviceUi.tools.close")}
          className="ml-auto"
          onClick={props.onClose}
        >
          <X />
        </Button>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto">
        {error ? (
          <p className="border-b bg-destructive/10 px-3 py-2 text-xs text-destructive">{error}</p>
        ) : null}
        {detail === null && !error && !device.physical ? (
          <div className="flex items-center gap-2 px-3 py-3 text-xs text-muted-foreground">
            <Spinner size="sm" /> {t("deviceUi.tools.readingSettings")}
          </div>
        ) : null}

        {props.hostDiagnostics ? (
          <Section title={t("deviceUi.tools.hostDiagnostics")}>
            <p className="whitespace-pre-line text-xs text-muted-foreground">
              {props.hostDiagnostics}
            </p>
          </Section>
        ) : null}

        {!device.physical && <><Section title={t("deviceUi.tools.app.title")}>
          <Row label={t("deviceUi.tools.app.foreground")}>
            <span className="truncate font-mono text-xs">{foregroundApp?.id ?? "-"}</span>
          </Row>
          {foregroundApp ? (
            <div className="flex gap-1.5">
              <Button
                size="xs"
                variant="outline"
                disabled={disabled}
                onClick={() => void act({ type: "terminateApp", appId: foregroundApp.id })}
              >
                {t("deviceUi.tools.app.terminate")}
              </Button>
              <Button
                size="xs"
                variant="outline"
                disabled={disabled}
                onClick={() => void act({ type: "launchApp", appId: foregroundApp.id })}
              >
                {t("deviceUi.tools.app.relaunch")}
              </Button>
            </div>
          ) : null}
          <SubmitRow
            placeholder="https://… / myapp://"
            action={t("deviceUi.tools.app.open")}
            disabled={disabled}
            onSubmit={(url) => act({ type: "openUrl", url })}
          />
          <SubmitRow
            placeholder={isIos ? t("deviceUi.tools.app.bundleIdPlaceholder") : t("deviceUi.tools.app.packagePlaceholder")}
            action={t("deviceUi.tools.app.launch")}
            disabled={disabled}
            onSubmit={(appId) => act({ type: "launchApp", appId })}
          />
        </Section>

        <Section title={isIos ? t("deviceUi.tools.simulator.title") : t("deviceUi.tools.emulator.title")}>
          <Row label={t("deviceUi.tools.appearance.title")}>
            <ToggleGroup
              aria-label={t("deviceUi.tools.appearance.title")}
              value={settings?.appearance ? [settings.appearance] : []}
              disabled={disabled}
              onValueChange={(value) => {
                const next = value[0];
                if (next === "light" || next === "dark")
                  void act({ type: "setAppearance", value: next });
              }}
            >
              <Toggle value="light">{t("deviceUi.tools.appearance.light")}</Toggle>
              <Toggle value="dark">{t("deviceUi.tools.appearance.dark")}</Toggle>
            </ToggleGroup>
          </Row>
          <Row label={t("deviceUi.tools.textSize.title")}>
            <ChoiceSelect
              ariaLabel={t("deviceUi.tools.textSize.title")}
              value={settings?.textSize ?? null}
              options={TEXT_SIZES}
              disabled={disabled}
              onChange={(value) => act({ type: "setTextSize", value })}
            />
          </Row>
          {isIos ? (
            <>
              <Row label={t("deviceUi.tools.appearance.liquidGlass")}>
                <ToggleGroup
                  aria-label={t("deviceUi.tools.appearance.liquidGlass")}
                  value={settings?.liquidGlass ? [settings.liquidGlass] : []}
                  disabled={disabled || settings?.liquidGlass === undefined}
                  onValueChange={(value) => {
                    const next = value[0];
                    if (next === "clear" || next === "tinted") {
                      void act({ type: "setLiquidGlass", value: next });
                    }
                  }}
                >
                  <Toggle value="clear">{t("deviceUi.tools.appearance.clear")}</Toggle>
                  <Toggle value="tinted">{t("deviceUi.tools.appearance.tinted")}</Toggle>
                </ToggleGroup>
              </Row>
              <Row label={t("deviceUi.tools.colorFilter.title")}>
                <ChoiceSelect
                  ariaLabel={t("deviceUi.tools.colorFilter.title")}
                  value={settings?.colorFilter ?? null}
                  options={COLOR_FILTERS}
                  disabled={disabled}
                  onChange={(value) => act({ type: "setColorFilter", value })}
                />
              </Row>
            </>
          ) : (
            <Row label={t("deviceUi.tools.orientation.title")}>
              <ChoiceSelect
                ariaLabel={t("deviceUi.tools.orientation.title")}
                value={null}
                placeholder={t("deviceUi.tools.orientation.rotateTo")}
                options={ORIENTATIONS}
                disabled={disabled}
                onChange={(value) => act({ type: "setOrientation", value })}
              />
            </Row>
          )}
          <Row label={t("deviceUi.tools.shake.title")}>
            <Button
              size="xs"
              variant="outline"
              disabled={disabled}
              onClick={() => void act({ type: "shake" })}
            >
              {t("deviceUi.tools.shake.action")}
            </Button>
          </Row>
          <SwitchRow
            label={t("deviceUi.tools.accessibility.reduceMotion")}
            checked={settings?.reduceMotion}
            disabled={disabled}
            onChange={(value) => act({ type: "setToggle", setting: "reduceMotion", value })}
          />
          {isIos ? (
            <>
              <SwitchRow
                label={t("deviceUi.tools.accessibility.increaseContrast")}
                checked={settings?.increaseContrast}
                disabled={disabled}
                onChange={(value) => act({ type: "setToggle", setting: "increaseContrast", value })}
              />
              <SwitchRow
                label={t("deviceUi.tools.accessibility.reduceTransparency")}
                checked={settings?.reduceTransparency}
                disabled={disabled}
                onChange={(value) =>
                  act({ type: "setToggle", setting: "reduceTransparency", value })
                }
              />
              <SwitchRow
                label={t("deviceUi.tools.accessibility.showBorders")}
                checked={settings?.showBorders}
                disabled={disabled}
                onChange={(value) => act({ type: "setToggle", setting: "showBorders", value })}
              />
              <SwitchRow
                label={t("deviceUi.tools.accessibility.voiceOver")}
                checked={settings?.voiceOver}
                disabled={disabled}
                onChange={(value) => act({ type: "setToggle", setting: "voiceOver", value })}
              />
            </>
          ) : (
            <SwitchRow
              label={t("deviceUi.tools.network.title")}
              checked={settings?.networkEnabled}
              disabled={disabled}
              onChange={(value) => act({ type: "setToggle", setting: "networkEnabled", value })}
            />
          )}
        </Section></>}

        <Section title={t("deviceUi.tools.accessibility.title")}>
          <SwitchRow
            label={t("deviceUi.tools.accessibility.overlayFrames")}
            checked={props.axOverlay}
            disabled={props.access === null}
            onChange={(value) => {
              props.onAxOverlayChange(value);
              return Promise.resolve();
            }}
          />
        </Section>

        {!device.physical && <><LocationSection
          disabled={disabled}
          canClear={isIos}
          onSet={(latitude, longitude) => act({ type: "setLocation", latitude, longitude })}
          onClear={() => act({ type: "clearLocation" })}
        />

        <PermissionsSection
          permissions={isIos ? IOS_PERMISSIONS : ANDROID_PERMISSIONS}
          canReset={isIos}
          defaultAppId={foregroundApp?.id ?? ""}
          disabled={disabled}
          onDecide={(appId, permission, decision) =>
            act({ type: "setPermission", appId, permission, decision })
          }
        />

        {isIos ? (
          <Section title={t("deviceUi.tools.push.title")}>
            <SubmitRow
              placeholder={t("deviceUi.tools.push.alertText")}
              action={t("deviceUi.tools.push.send")}
              disabled={disabled || !foregroundApp}
              onSubmit={(payload) =>
                foregroundApp
                  ? act({ type: "sendPush", appId: foregroundApp.id, payload })
                  : Promise.resolve(false)
              }
            />
            {!foregroundApp ? (
              <p className="text-xs text-muted-foreground">{t("deviceUi.tools.push.openAppFirst")}</p>
            ) : null}
          </Section>
        ) : null}

        {isIos && props.access ? <EventLogSection access={props.access} device={device} /> : null}</>}
      </div>
    </div>
  );
}

function Section(props: { readonly title: string; readonly children: React.ReactNode }) {
  return (
    <section className="flex flex-col gap-2 border-b px-3 py-2.5 last:border-b-0">
      <h3 className="text-xs font-medium text-muted-foreground">{props.title}</h3>
      {props.children}
    </section>
  );
}

function Row(props: { readonly label: string; readonly children: React.ReactNode }) {
  return (
    <div className="flex min-h-7 items-center justify-between gap-3">
      <span className="shrink-0 text-xs text-muted-foreground">{props.label}</span>
      <div className="flex min-w-0 items-center justify-end">{props.children}</div>
    </div>
  );
}

function SwitchRow(props: {
  readonly label: string;
  readonly checked: boolean | undefined;
  readonly disabled: boolean;
  readonly onChange: (value: boolean) => Promise<unknown>;
}) {
  return (
    <Row label={props.label}>
      <Switch
        size="sm"
        aria-label={props.label}
        checked={props.checked ?? false}
        disabled={props.disabled || props.checked === undefined}
        onCheckedChange={(checked) => void props.onChange(checked)}
      />
    </Row>
  );
}

function ChoiceSelect<V extends string>(props: {
  readonly ariaLabel: string;
  readonly value: V | null;
  readonly options: ReadonlyArray<{ readonly value: V; readonly label: string }>;
  readonly disabled: boolean;
  readonly placeholder?: string;
  readonly onChange: (value: V) => Promise<unknown>;
}) {
  const t = useWebT();
  const current = props.options.find((option) => option.value === props.value);
  return (
    <Select
      value={props.value}
      disabled={props.disabled}
      onValueChange={(value) => {
        if (value !== null && value !== props.value) void props.onChange(value as V);
      }}
    >
      <SelectTrigger size="xs" className="w-40" aria-label={props.ariaLabel}>
        <SelectValue>
          {current ? (
            current.label
          ) : (
            <span className="text-muted-foreground">{props.placeholder ?? t("deviceUi.tools.unknown")}</span>
          )}
        </SelectValue>
      </SelectTrigger>
      <SelectPopup align="end" alignItemWithTrigger={false}>
        {props.options.map((option) => (
          <SelectItem key={option.value} value={option.value}>
            {option.label}
          </SelectItem>
        ))}
      </SelectPopup>
    </Select>
  );
}

function SubmitRow(props: {
  readonly placeholder: string;
  readonly action: string;
  readonly disabled: boolean;
  readonly onSubmit: (value: string) => Promise<boolean>;
}) {
  const imeForm = useImeSafeFormProps();
  const [value, setValue] = useState("");
  const submit = () => {
    const trimmed = value.trim();
    if (!trimmed) return;
    void props.onSubmit(trimmed).then((sent) => {
      if (sent) setValue("");
    });
  };
  return (
    <form {...imeForm}
      className="flex gap-1.5"
      onSubmit={(event) => {
        event.preventDefault();
        submit();
      }}
    >
      <Input
        size="compact"
        font="mono"
        className="min-w-0 flex-1"
        placeholder={props.placeholder}
        value={value}
        disabled={props.disabled}
        onChange={(event) => setValue(event.target.value)}
      />
      <Button
        type="submit"
        size="xs"
        variant="outline"
        disabled={props.disabled || value.trim().length === 0}
      >
        {props.action}
      </Button>
    </form>
  );
}

function LocationSection(props: {
  readonly disabled: boolean;
  readonly canClear: boolean;
  readonly onSet: (latitude: number, longitude: number) => Promise<unknown>;
  readonly onClear: () => Promise<unknown>;
}) {
  const t = useWebT();
  const [latitude, setLatitude] = useState("");
  const LOCATION_PRESETS = [
    { label: t("deviceUi.tools.location.sanFrancisco"), latitude: 37.7749, longitude: -122.4194 },
    { label: t("deviceUi.tools.location.newYork"), latitude: 40.7128, longitude: -74.006 },
    { label: t("deviceUi.tools.location.london"), latitude: 51.5074, longitude: -0.1278 },
    { label: t("deviceUi.tools.location.stockholm"), latitude: 59.3293, longitude: 18.0686 },
    { label: t("deviceUi.tools.location.tokyo"), latitude: 35.6762, longitude: 139.6503 },
  ] as const;
  const [longitude, setLongitude] = useState("");
  const parsed = { latitude: Number(latitude), longitude: Number(longitude) };
  const valid =
    latitude.trim() !== "" &&
    longitude.trim() !== "" &&
    Math.abs(parsed.latitude) <= 90 &&
    Math.abs(parsed.longitude) <= 180;
  return (
    <Section title={t("deviceUi.tools.location.title")}>
      <div className="flex gap-1.5">
        <Input
          size="compact"
          font="mono"
          className="min-w-0 flex-1"
          placeholder={t("deviceUi.tools.location.latitude")}
          inputMode="decimal"
          value={latitude}
          disabled={props.disabled}
          onChange={(event) => setLatitude(event.target.value)}
        />
        <Input
          size="compact"
          font="mono"
          className="min-w-0 flex-1"
          placeholder={t("deviceUi.tools.location.longitude")}
          inputMode="decimal"
          value={longitude}
          disabled={props.disabled}
          onChange={(event) => setLongitude(event.target.value)}
        />
      </div>
      <div className="flex flex-wrap items-center gap-1.5">
        <Select<string | null>
          value={null}
          disabled={props.disabled}
          onValueChange={(value) => {
            const preset = LOCATION_PRESETS.find((candidate) => candidate.label === value);
            if (!preset) return;
            setLatitude(String(preset.latitude));
            setLongitude(String(preset.longitude));
            void props.onSet(preset.latitude, preset.longitude);
          }}
        >
          <SelectTrigger size="xs" className="w-32" aria-label={t("deviceUi.tools.location.preset")}>
            <SelectValue>
              <span className="text-muted-foreground">{t("deviceUi.tools.location.choosePreset")}</span>
            </SelectValue>
          </SelectTrigger>
          <SelectPopup align="start" alignItemWithTrigger={false}>
            {LOCATION_PRESETS.map((preset) => (
              <SelectItem key={preset.label} value={preset.label}>
                {preset.label}
              </SelectItem>
            ))}
          </SelectPopup>
        </Select>
        <Button
          size="xs"
          variant="outline"
          disabled={props.disabled || !valid}
          onClick={() => void props.onSet(parsed.latitude, parsed.longitude)}
        >
          {t("deviceUi.tools.location.set")}
        </Button>
        {props.canClear ? (
          <Button
            size="xs"
            variant="ghost"
            disabled={props.disabled}
            onClick={() => {
              setLatitude("");
              setLongitude("");
              void props.onClear();
            }}
          >
            {t("deviceUi.tools.appearance.clear")}
          </Button>
        ) : null}
      </div>
    </Section>
  );
}

function PermissionsSection(props: {
  readonly permissions: ReadonlyArray<{ value: DevicePermission; label: string }>;
  readonly canReset: boolean;
  readonly defaultAppId: string;
  readonly disabled: boolean;
  readonly onDecide: (
    appId: string,
    permission: DevicePermission,
    decision: "grant" | "revoke" | "reset",
  ) => Promise<unknown>;
}) {
  const t = useWebT();
  const [appId, setAppId] = useState("");
  const [permission, setPermission] = useState<DevicePermission>("camera");
  const resolvedAppId = appId.trim() || props.defaultAppId;
  const decide = (decision: "grant" | "revoke" | "reset") =>
    void props.onDecide(resolvedAppId, permission, decision);
  return (
    <Section title={t("deviceUi.tools.permission.title")}>
      <Input
        size="compact"
        font="mono"
        placeholder={props.defaultAppId || t("deviceUi.tools.permission.appId")}
        value={appId}
        disabled={props.disabled}
        onChange={(event) => setAppId(event.target.value)}
      />
      <div className="flex flex-wrap items-center gap-1.5">
        <ChoiceSelect
          ariaLabel={t("deviceUi.tools.permission.label")}
          value={permission}
          options={props.permissions}
          disabled={props.disabled}
          onChange={(value) => {
            setPermission(value);
            return Promise.resolve();
          }}
        />
        <Button
          size="xs"
          variant="outline"
          disabled={props.disabled || !resolvedAppId}
          onClick={() => decide("grant")}
        >
          {t("deviceUi.tools.permission.grant")}
        </Button>
        <Button
          size="xs"
          variant="outline"
          disabled={props.disabled || !resolvedAppId}
          onClick={() => decide("revoke")}
        >
          {t("deviceUi.tools.permission.revoke")}
        </Button>
        {props.canReset ? (
          <Button
            size="xs"
            variant="ghost"
            disabled={props.disabled || !resolvedAppId}
            onClick={() => decide("reset")}
          >
            {t("deviceUi.tools.permission.reset")}
          </Button>
        ) : null}
      </div>
    </Section>
  );
}

function EventLogSection(props: {
  readonly access: DeviceHubAccess;
  readonly device: DeviceSummary;
}) {
  const t = useWebT();
  const [open, setOpen] = useState(false);

  return (
    <Collapsible open={open} onOpenChange={setOpen}>
      <CollapsibleTrigger className="flex w-full items-center gap-1.5 border-b px-3 py-2.5 text-left text-xs font-medium text-muted-foreground">
        {t("deviceUi.tools.events.title")}
        <ChevronDown
          className={cn("ml-auto size-3.5 transition-transform", open && "rotate-180")}
        />
      </CollapsibleTrigger>
      <CollapsiblePanel>
        <EventLogEntries access={props.access} device={props.device} />
      </CollapsiblePanel>
    </Collapsible>
  );
}

// The panel unmounts while closed, so the log streams only while it is open.
function EventLogEntries(props: {
  readonly access: DeviceHubAccess;
  readonly device: DeviceSummary;
}) {
  const t = useWebT();
  const entries = useAtomValue(
    deviceEventLogAtom({
      access: props.access,
      platform: props.device.platform,
      deviceId: props.device.id,
    }),
  );
  return (
    <ol className="max-h-64 overflow-y-auto px-3 py-2 font-mono text-2xs leading-relaxed">
      {entries.length === 0 ? (
        <li className="text-muted-foreground">{t("deviceUi.tools.events.empty")}</li>
      ) : (
        entries.map((entry) => (
          <li key={entry.id} className="flex gap-2">
            <span className="shrink-0 text-muted-foreground">{entry.timestamp.slice(11, 19)}</span>
            <span className="truncate">{entry.summary}</span>
          </li>
        ))
      )}
    </ol>
  );
}
