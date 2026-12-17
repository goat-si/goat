import type { ReactNode } from "react";

type SheetDismissAction =
  | { readonly onCancel: () => void; readonly onClose?: never }
  | { readonly onClose: () => void; readonly onCancel?: never }
  | { readonly onCancel?: undefined; readonly onClose?: undefined };

type SheetConfirmation = {
  readonly label: string;
  readonly onPress: () => void;
  readonly disabled?: boolean;
  readonly loading?: boolean;
};

export type SheetHeaderProps = SheetDismissAction & {
  readonly title: string;
  readonly subtitle?: string;
  readonly accessibilityLabel?: string;
  readonly dismissDisabled?: boolean;
  readonly onBack?: () => void;
  readonly backAccessibilityLabel?: string;
  readonly backLabel?: string;
  readonly showBottomBorder?: boolean;
  readonly confirm?: SheetConfirmation;
  readonly presentation?: "native" | "inline";
  readonly trailing?: ReactNode;
};

export type SheetCloseButtonProps = (
  | { readonly onCancel: () => void; readonly onClose?: never }
  | { readonly onClose: () => void; readonly onCancel?: never }
) & {
  readonly accessibilityLabel?: string;
  readonly disabled?: boolean;
};
