import { desktopText, type DesktopTextId, type DesktopTextVars } from "../i18n/desktopText.ts";

type DiagnosticVars = DesktopTextVars | (() => DesktopTextVars);
/** A GOAT-authored updater failure. External and OS errors remain ordinary Errors. */
export class UpdateDiagnostic extends Error {
  readonly textId: DesktopTextId;
  readonly textVars: DiagnosticVars | undefined;

  constructor(textId: DesktopTextId, textVars?: DiagnosticVars) {
    super(desktopText(textId, typeof textVars === "function" ? textVars() : textVars));
    this.textId = textId;
    this.textVars = textVars;
  }

  localizedMessage(): string {
    return desktopText(this.textId, typeof this.textVars === "function" ? this.textVars() : this.textVars);
  }
}

export class UpdateCheckTimeout extends UpdateDiagnostic {
  constructor() {
    super("updateServerTimeout");
  }
}
