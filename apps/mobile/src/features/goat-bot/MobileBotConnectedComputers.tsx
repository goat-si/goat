import type { EnvironmentId } from "@goat2/contracts";
import { Text, View } from "react-native";

import { MobileBotPanelEmpty } from "./MobileBotPanelEmpty";
import {
  mobileBotComputerReachable,
  mobileBotComputerStateText,
  type MobileBotComputerRow,
} from "./mobileBotComputerRows";
import {
  MobileBotActionChip,
  MobileBotMetaChip,
  MobileBotSvgIcon,
} from "./MobileBotSvgChips";
import { useMobileBotComputers } from "./useMobileBotComputers";

/** Rows shown before the rest are counted; Manage computers lists them all. */
export const MOBILE_BOT_COMPUTER_ROWS = 5;

function ComputerRow(props: { readonly row: MobileBotComputerRow }) {
  const { row } = props;
  const state = mobileBotComputerStateText(row);
  const reachable = mobileBotComputerReachable(row);
  const icon = row.via === null ? "laptop" : "server";
  return (
    <View
      accessible
      accessibilityLabel={[row.label, row.home ? "home computer" : "", state]
        .filter(Boolean)
        .join(", ")}
      className="min-h-[44px] flex-row items-center gap-3 py-1.5"
    >
      <MobileBotSvgIcon
        name={icon}
        size={16}
        colorClassName={reachable ? "accent-icon" : "accent-icon-muted"}
        testID={`bot-computer-icon-${row.id}`}
      />
      <View className="min-w-0 flex-1 gap-1">
        <View className="flex-row flex-wrap items-center gap-2">
          <Text numberOfLines={1} className="shrink font-medium text-foreground">
            {row.label}
          </Text>
          {row.home ? (
            <MobileBotMetaChip label="Home" />
          ) : null}
        </View>
        <MobileBotMetaChip
          dotClassName={reachable ? "bg-status-online" : "bg-icon-muted"}
          label={state}
          testID={`bot-computer-state-${row.id}`}
        />
      </View>
    </View>
  );
}

/**
 * The computers this bot can work on, with how each can be reached now. Kept apart from the work
 * it runs: a computer with nothing running still shows, and running work never adds a computer.
 */
export function MobileBotConnectedComputers(props: {
  readonly environmentId: EnvironmentId | null;
  readonly botName: string;
  /** Opens the saved computers in Settings; Back returns to this bot. */
  readonly onManage?: (() => void) | undefined;
  /** Opens pairing in Settings; the person scans a code from the other computer there. */
  readonly onPair?: (() => void) | undefined;
}) {
  const rows = useMobileBotComputers(props.environmentId);
  const actions =
    props.onManage || props.onPair ? (
      <View className="flex-row flex-wrap gap-2 pt-1">
        {props.onManage ? (
          <MobileBotActionChip icon="sliders" label="Manage computers" onPress={props.onManage} />
        ) : null}
        {props.onPair ? (
          <MobileBotActionChip icon="laptop" label="Pair a computer" onPress={props.onPair} />
        ) : null}
      </View>
    ) : null;
  if (rows === null)
    return (
      <View accessible accessibilityLabel="Checking computers…" className="gap-3 py-3">
        {[0, 1].map((index) => (
          <View key={index} className="h-6 rounded bg-subtle-strong" />
        ))}
      </View>
    );
  if (rows.length === 0)
    return (
      <View className="py-1">
        <MobileBotPanelEmpty
          title="No computers on this phone yet"
          next={`Pair a computer so ${props.botName} can run work there.`}
        />
        {actions}
      </View>
    );
  const shown = rows.slice(0, MOBILE_BOT_COMPUTER_ROWS);
  const reachable = rows.filter(mobileBotComputerReachable).length;
  return (
    <View className="gap-1 py-2">
      <Text className="text-sm text-foreground-muted">
        {reachable} of {rows.length} reachable now
      </Text>
      {shown.map((row) => (
        <ComputerRow key={row.id} row={row} />
      ))}
      {rows.length > shown.length ? (
        <Text className="text-sm text-foreground-muted">
          {rows.length - shown.length} more in Settings
        </Text>
      ) : null}
      {actions}
    </View>
  );
}
