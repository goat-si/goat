import { de } from "@daypicker/react/locale/de";
import { es } from "@daypicker/react/locale/es";
import { fr } from "@daypicker/react/locale/fr";
import { ja } from "@daypicker/react/locale/ja";
import { ko } from "@daypicker/react/locale/ko";
import { ptBR } from "@daypicker/react/locale/pt-BR";
import { ru } from "@daypicker/react/locale/ru";
import { zhCN } from "@daypicker/react/locale/zh-CN";
import { useGT, useLocale } from "gt-react";
import { useId, useState } from "react";
import { useNavigate } from "~/npm-shims/tanstack-react-router.tsx";
import {
  localSnoozeDate,
  localSnoozeTime,
  resolveCustomSnooze,
  type CustomSnoozeInput,
} from "@goat2/client-runtime/state/thread-settled";
import { Button } from "./ui/button";
import { CalendarIcon, Settings2Icon } from "~/components/solar";
import { Calendar } from "./ui/calendar";
import { weekStartsOn } from "../timestampFormat";
import { useNowMinute } from "../hooks/useNowMinute";
import { Popover, PopoverTrigger, PopoverPopup } from "./ui/popover";
import { Input } from "./ui/input";
import { Label } from "./ui/label";
import { Toggle, ToggleGroup } from "./ui/toggle-group";
import { Select, SelectTrigger, SelectValue, SelectPopup, SelectItem } from "./ui/select";
import {
  NumberField,
  NumberFieldGroup,
  NumberFieldInput,
  NumberFieldDecrement,
  NumberFieldIncrement,
} from "./ui/number-field";
import {
  Dialog,
  DialogPopup,
  DialogHeader,
  DialogTitle,
  DialogDescription,
  DialogPanel,
  DialogFooter,
} from "./ui/dialog";

// The request store and its host live in CustomSnoozeDialogHost.tsx (entry chunk); this dialog is the chunk it loads.
import { finishCustomSnooze as finish } from "./CustomSnoozeDialogHost.tsx";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";

function startOfLocalDay(ms: number) {
  const day = new Date(ms);
  day.setHours(0, 0, 0, 0);
  return day;
}

const calendarLocales: Record<string, typeof de | undefined> = {
  de,
  es,
  fr,
  ja,
  ko,
  "pt-BR": ptBR,
  ru,
  zh: zhCN,
};

export function CustomSnoozeDialog() {
  const imeForm = useImeSafeFormProps();
  const gt = useGT();
  const locale = useLocale();
  const id = useId();
  const navigate = useNavigate();
  const [initial] = useState(() => new Date(Date.now() + 3_600_000));
  const nowMinute = useNowMinute();
  // Follows the clock so a dialog left open past midnight stops offering yesterday.
  const today = startOfLocalDay(Date.parse(`${nowMinute}Z`));
  const [mode, setMode] = useState<CustomSnoozeInput["mode"]>("date");
  const [date, setDate] = useState(initial);
  const [calendarOpen, setCalendarOpen] = useState(false);
  const [time, setTime] = useState(localSnoozeTime(initial));
  const [amount, setAmount] = useState("2");
  const [unit, setUnit] = useState<"minutes" | "hours" | "days">("hours");
  const [error, setError] = useState<string | null>(null);
  const input: CustomSnoozeInput =
    mode === "date" ? { mode, date: localSnoozeDate(date), time } : { mode, amount, unit };
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) finish(null);
      }}
    >
      <DialogPopup className="sm:max-w-sm">
        <form {...imeForm}
          className="flex min-h-0 flex-col"
          onSubmit={(event) => {
            event.preventDefault();
            const snoozedUntil = resolveCustomSnooze(input, new Date());
            if (!snoozedUntil) {
              setError(
                mode === "date"
                  ? gt("Choose a valid date and time in the future.")
                  : gt("Enter a positive duration."),
              );
              return;
            }
            finish({ snoozedUntil });
          }}
        >
          <DialogHeader>
            <DialogTitle>{gt("Custom snooze")}</DialogTitle>
            <DialogDescription>
              {gt("Choose when snoozed threads return to your inbox.")}
            </DialogDescription>
          </DialogHeader>
          <DialogPanel>
            <div className="flex flex-col gap-4">
              <ToggleGroup
                aria-label={gt("Schedule type")}
                className="w-full *:flex-1"
                value={[mode]}
                onValueChange={(next) => {
                  const value = next[0];
                  if (value === "date" || value === "duration") setMode(value);
                  setError(null);
                }}
              >
                <Toggle value="date">{gt("Date and time")}</Toggle>
                <Toggle value="duration">{gt("Duration")}</Toggle>
              </ToggleGroup>
              <div className="flex flex-col gap-4">
                {mode === "date" ? (
                  <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                    <div className="flex min-w-0 flex-col gap-2">
                      <Label htmlFor={`${id}-date`}>{gt("Date")}</Label>
                      <Popover open={calendarOpen} onOpenChange={setCalendarOpen}>
                        <PopoverTrigger
                          render={
                            <Button
                              id={`${id}-date`}
                              variant="outline"
                              className="w-full justify-between"
                            />
                          }
                        >
                          {date.toLocaleDateString(locale, {
                            month: "short",
                            day: "numeric",
                            year: "numeric",
                          })}
                          <CalendarIcon className="size-4 text-muted-foreground" />
                        </PopoverTrigger>
                        <PopoverPopup align="start" aria-label={gt("Choose snooze date")}>
                          <Calendar
                            locale={calendarLocales[locale]}
                            lang={locale}
                            mode="single"
                            required
                            selected={date}
                            defaultMonth={date}
                            {...(weekStartsOn === undefined ? {} : { weekStartsOn })}
                            disabled={{ before: today }}
                            onSelect={(selected) => {
                              setDate(selected);
                              setCalendarOpen(false);
                              setError(null);
                            }}
                          />
                        </PopoverPopup>
                      </Popover>
                    </div>
                    <Label className="flex min-w-0 flex-col items-stretch" htmlFor={`${id}-time`}>
                      {gt("Time")}
                      <Input
                        nativeInput
                        id={`${id}-time`}
                        className="h-9 sm:h-8"
                        type="time"
                        required
                        value={time}
                        onChange={(event) => {
                          setTime(event.target.value);
                          setError(null);
                        }}
                      />
                    </Label>
                  </div>
                ) : (
                  <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                    <NumberField
                      id={`${id}-amount`}
                      min={0}
                      step="any"
                      value={amount === "" ? null : Number(amount)}
                      onValueChange={(value) => {
                        setAmount(value === null ? "" : String(value));
                        setError(null);
                      }}
                    >
                      <Label htmlFor={`${id}-amount`}>{gt("Snooze for")}</Label>
                      <NumberFieldGroup>
                        <NumberFieldDecrement aria-label={gt("Decrease duration")} />
                        <NumberFieldInput required />
                        <NumberFieldIncrement aria-label={gt("Increase duration")} />
                      </NumberFieldGroup>
                    </NumberField>
                    <Label className="flex min-w-0 flex-col items-stretch" htmlFor={`${id}-unit`}>
                      {gt("Unit")}
                      <Select
                        value={unit}
                        items={{ minutes: gt("Minutes"), hours: gt("Hours"), days: gt("Days") }}
                        onValueChange={(value) => {
                          if (value === "minutes" || value === "hours" || value === "days")
                            setUnit(value);
                          setError(null);
                        }}
                      >
                        <SelectTrigger id={`${id}-unit`} className="min-w-0">
                          <SelectValue />
                        </SelectTrigger>
                        <SelectPopup>
                          <SelectItem value="minutes">{gt("Minutes")}</SelectItem>
                          <SelectItem value="hours">{gt("Hours")}</SelectItem>
                          <SelectItem value="days">{gt("Days")}</SelectItem>
                        </SelectPopup>
                      </Select>
                    </Label>
                  </div>
                )}
              </div>
            </div>
            {error && (
              <p role="alert" className="text-xs text-[var(--signal-danger-text)]">
                {error}
              </p>
            )}
          </DialogPanel>
          <DialogFooter>
            <Button
              type="button"
              variant="ghost-muted"
              size="sm"
              className="sm:mr-auto"
              onClick={() => {
                finish(null);
                void navigate({ to: "/settings/general", hash: "snooze-options" });
              }}
            >
              <Settings2Icon aria-hidden="true" />
              {gt("Edit snooze options")}
            </Button>
            <Button type="button" variant="outline" size="sm" onClick={() => finish(null)}>
              {gt("Cancel")}
            </Button>
            <Button type="submit" size="sm">{gt("Snooze")}</Button>
          </DialogFooter>
        </form>
      </DialogPopup>
    </Dialog>
  );
}
