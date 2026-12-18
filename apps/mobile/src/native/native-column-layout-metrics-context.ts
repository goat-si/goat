import { createContext } from "react";
import type { NativeLayoutMetrics } from "../lib/reserved-regions";

// Column reservations come from UIKit's layout, outside the resizing navigator.
export const NativeColumnLayoutMetricsContext = createContext<NativeLayoutMetrics | null>(null);
