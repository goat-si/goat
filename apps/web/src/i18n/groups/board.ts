// Lazy English catalog group for the board. Importing this module registers its strings for t().
import { registerWebStrings } from "../index.ts";
import ns_board from "../translations/en/board.json";

registerWebStrings({ ...ns_board });
