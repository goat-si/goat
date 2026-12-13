import "~/i18n/groups/office";
import { useId } from "react";
import { Button } from "~/components/ui/button";
import { Input } from "~/components/ui/input";
import { useWebT } from "~/timeline/webI18n";
import { useImeSafeFormProps } from "~/ui-state/imeForm";

export function FilePasswordPrompt(props: {
  readonly incorrect: boolean;
  readonly onSubmit: (password: string) => void;
}) {
  const t = useWebT();
  const status = useId();
  const imeFormProps = useImeSafeFormProps();

  return (
    <form
      {...imeFormProps}
      className="flex min-h-0 flex-1 flex-col items-center justify-center gap-3 p-4"
      onSubmit={(event) => {
        event.preventDefault();
        event.stopPropagation();
        const form = event.currentTarget;
        const password = new FormData(form).get("password");
        form.reset();
        if (typeof password === "string" && password.length > 0) props.onSubmit(password);
      }}
    >
      <p id={status} role={props.incorrect ? "alert" : "status"} className="text-sm">
        {t(props.incorrect ? "office.password.incorrect" : "office.password.required")}
      </p>
      <div className="flex w-full max-w-xs gap-2">
        <div className="min-w-0 flex-1">
          <Input
            type="password"
            name="password"
            aria-label={t("office.password.label")}
            aria-describedby={status}
            autoComplete="off"
            autoFocus={props.incorrect}
            required
          />
        </div>
        <Button type="submit">{t("office.password.unlock")}</Button>
      </div>
    </form>
  );
}
