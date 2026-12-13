import {
  MAX_SIDEBAR_AUTO_SETTLE_AFTER_DAYS,
  MIN_SIDEBAR_AUTO_SETTLE_AFTER_DAYS,
} from "@goat2/contracts";
import type { ComponentProps } from "react";
import { NumberField } from "../../../components/ui/NumberField";
import { useSafeGT } from "../../../i18n/safeGT";

export type AutoSettleDaysFieldProps = Pick<
  ComponentProps<typeof NumberField>,
  "value" | "onValueChange" | "disabled"
>;

export function AutoSettleDaysField(props: AutoSettleDaysFieldProps) {
  const gt = useSafeGT();
  return (
    <NumberField
      {...props}
      min={MIN_SIDEBAR_AUTO_SETTLE_AFTER_DAYS}
      max={MAX_SIDEBAR_AUTO_SETTLE_AFTER_DAYS}
      label={gt("Days before auto-settle")}
      formatValue={(value) => gt("{count, plural, one {# day} other {# days}}", { count: value })}
    />
  );
}
