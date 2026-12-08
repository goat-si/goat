// Settings > Security & System > Secrets for another machine (true inside it): a value typed here goes to that machine once and is not
// kept in this window, so its forms clear the typed value after a failed send too (the person types it again).
import { createContext } from "react";

export const ForgetSecretValueOnFailure = createContext(false);
