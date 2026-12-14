import { invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { LuTrash2 } from "react-icons/lu";
import { LoadingButton } from "@/components/loading-button";
import { AnimatedSwitch } from "@/components/ui/animated-switch";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { RadioGroup, RadioGroupItem } from "@/components/ui/radio-group";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { translateBackendError } from "@/lib/backend-errors";
import { showErrorToast, showSuccessToast } from "@/lib/toast-utils";
import { cn } from "@/lib/utils";

interface ScriptSummary {
  id: string;
  name: string;
}

interface ScheduleDraft {
  script_id: string;
  profile_ids: string[];
  cron: string;
  timezone: string;
  enabled: boolean;
  concurrency: number;
  stop_after: boolean;
}

interface ScriptSchedule extends ScheduleDraft {
  id: string;
  next_fire_at: number | null;
  last_fired_at: number | null;
  last_error: string | null;
}

interface BatchStatus {
  batch_id: string;
  state: string;
  counts: { succeeded: number; failed: number; cancelled: number };
}

const ALL_DAYS = [0, 1, 2, 3, 4, 5, 6];
const POLL_MS = 2_000;

/** The five-field cron of a time of day on some weekdays (0 = Sunday). */
export function cronFor(time: string, days: number[]): string {
  const [hour = "0", minute = "0"] = time.split(":");
  const dow =
    days.length === 0 || days.length === 7
      ? "*"
      : [...days].sort((a, b) => a - b).join(",");
  return `${Number(minute)} ${Number(hour)} * * ${dow}`;
}

function localZone(): string {
  return Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
}

/** Follow a batch until it ends and say how it went. */
async function followBatch(
  batchId: string,
  t: ReturnType<typeof useTranslation>["t"],
) {
  for (;;) {
    await new Promise((resolve) => setTimeout(resolve, POLL_MS));
    let status: BatchStatus;
    try {
      status = await invoke<BatchStatus>("get_script_batch_status", {
        batchId,
      });
    } catch {
      return;
    }
    if (status.state === "running") continue;
    const { succeeded, failed, cancelled } = status.counts;
    const summary = t("runScript.finished", {
      succeeded,
      failed: failed + cancelled,
    });
    if (failed + cancelled > 0) showErrorToast(summary);
    else showSuccessToast(summary);
    return;
  }
}

interface RunScriptDialogProps {
  isOpen: boolean;
  onClose: () => void;
  profileIds: string[];
}

export function RunScriptDialog({
  isOpen,
  onClose,
  profileIds,
}: RunScriptDialogProps) {
  const { t, i18n } = useTranslation();
  const [scripts, setScripts] = useState<ScriptSummary[]>([]);
  const [schedules, setSchedules] = useState<ScriptSchedule[]>([]);
  const [scriptId, setScriptId] = useState("");
  const [mode, setMode] = useState<"now" | "schedule">("now");
  const [time, setTime] = useState("09:00");
  const [days, setDays] = useState<number[]>(ALL_DAYS);
  const [customCron, setCustomCron] = useState(false);
  const [cron, setCron] = useState("0 9 * * *");
  const [concurrency, setConcurrency] = useState(2);
  const [stopAfter, setStopAfter] = useState(true);
  const [busy, setBusy] = useState(false);
  const zone = useMemo(localZone, []);

  const loadSchedules = useCallback(async () => {
    try {
      setSchedules(await invoke<ScriptSchedule[]>("list_script_schedules"));
    } catch (err) {
      showErrorToast(translateBackendError(t, err));
    }
  }, [t]);

  useEffect(() => {
    if (!isOpen) return;
    setMode("now");
    void (async () => {
      try {
        const list = await invoke<ScriptSummary[]>("list_scripts");
        setScripts(list);
        setScriptId((current) =>
          list.some((s) => s.id === current) ? current : (list[0]?.id ?? ""),
        );
      } catch (err) {
        showErrorToast(translateBackendError(t, err));
      }
    })();
    void loadSchedules();
  }, [isOpen, loadSchedules, t]);

  const weekdayNames = useMemo(() => {
    const format = new Intl.DateTimeFormat(i18n.language, {
      weekday: "short",
    });
    // 2023-01-01 was a Sunday.
    return ALL_DAYS.map((day) =>
      format.format(new Date(Date.UTC(2023, 0, 1 + day, 12))),
    );
  }, [i18n.language]);

  const formatAt = useCallback(
    (seconds: number) =>
      new Intl.DateTimeFormat(i18n.language, {
        dateStyle: "medium",
        timeStyle: "short",
      }).format(new Date(seconds * 1000)),
    [i18n.language],
  );

  const scriptSchedules = schedules.filter((s) => s.script_id === scriptId);
  const scheduleCron = customCron ? cron.trim() : cronFor(time, days);

  const toggleDay = (day: number) => {
    setDays((current) =>
      current.includes(day)
        ? current.filter((d) => d !== day)
        : [...current, day],
    );
  };

  const handleSubmit = async () => {
    if (!scriptId) return;
    setBusy(true);
    try {
      if (mode === "now") {
        const batch = await invoke<BatchStatus>("run_script_batch", {
          request: {
            script_id: scriptId,
            profile_ids: profileIds,
            concurrency,
            stop_after: stopAfter,
            launch: true,
            stagger_min_ms: 1_000,
            stagger_max_ms: 3_000,
          },
        });
        showSuccessToast(t("runScript.started", { count: profileIds.length }));
        void followBatch(batch.batch_id, t);
        onClose();
      } else {
        const draft: ScheduleDraft = {
          script_id: scriptId,
          profile_ids: profileIds,
          cron: scheduleCron,
          timezone: zone,
          enabled: true,
          concurrency,
          stop_after: stopAfter,
        };
        const saved = await invoke<ScriptSchedule>("save_script_schedule", {
          draft,
        });
        showSuccessToast(
          t("runScript.scheduled", {
            when: saved.next_fire_at ? formatAt(saved.next_fire_at) : "",
          }),
        );
        await loadSchedules();
      }
    } catch (err) {
      showErrorToast(translateBackendError(t, err));
    } finally {
      setBusy(false);
    }
  };

  const setEnabled = async (schedule: ScriptSchedule, enabled: boolean) => {
    try {
      const draft: ScheduleDraft = {
        script_id: schedule.script_id,
        profile_ids: schedule.profile_ids,
        cron: schedule.cron,
        timezone: schedule.timezone,
        enabled,
        concurrency: schedule.concurrency,
        stop_after: schedule.stop_after,
      };
      await invoke("save_script_schedule", {
        scheduleId: schedule.id,
        draft,
      });
      await loadSchedules();
    } catch (err) {
      showErrorToast(translateBackendError(t, err));
    }
  };

  const remove = async (schedule: ScriptSchedule) => {
    try {
      await invoke("delete_script_schedule", { scheduleId: schedule.id });
      await loadSchedules();
    } catch (err) {
      showErrorToast(translateBackendError(t, err));
    }
  };

  return (
    <Dialog open={isOpen} onOpenChange={onClose}>
      <DialogContent className="max-w-md">
        <DialogHeader>
          <DialogTitle>{t("runScript.title")}</DialogTitle>
          <DialogDescription>
            {t("runScript.description", { count: profileIds.length })}
          </DialogDescription>
        </DialogHeader>

        {scripts.length === 0 ? (
          <p className="text-sm text-muted-foreground">
            {t("runScript.noScripts")}
          </p>
        ) : (
          <div className="space-y-4">
            <div className="space-y-2">
              <Label>{t("runScript.script")}</Label>
              <Select value={scriptId} onValueChange={setScriptId}>
                <SelectTrigger className="w-full">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {scripts.map((script) => (
                    <SelectItem key={script.id} value={script.id}>
                      {script.name}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>

            <RadioGroup
              value={mode}
              onValueChange={(value) => setMode(value as "now" | "schedule")}
              className="flex gap-4"
            >
              <Label className="flex items-center gap-2 font-normal">
                <RadioGroupItem value="now" />
                {t("runScript.modeNow")}
              </Label>
              <Label className="flex items-center gap-2 font-normal">
                <RadioGroupItem value="schedule" />
                {t("runScript.modeSchedule")}
              </Label>
            </RadioGroup>

            {mode === "schedule" && (
              <div className="space-y-3 rounded-lg bg-foreground/5 p-3">
                {customCron ? (
                  <div className="space-y-1">
                    <Label htmlFor="run-script-cron">
                      {t("runScript.cron")}
                    </Label>
                    <Input
                      id="run-script-cron"
                      value={cron}
                      onChange={(e) => setCron(e.target.value)}
                      className="font-mono"
                    />
                  </div>
                ) : (
                  <>
                    <div className="flex items-center gap-2">
                      <Label htmlFor="run-script-time">
                        {t("runScript.time")}
                      </Label>
                      <Input
                        id="run-script-time"
                        type="time"
                        value={time}
                        onChange={(e) => setTime(e.target.value || "00:00")}
                        className="w-32"
                      />
                    </div>
                    <div
                      className="flex flex-wrap gap-1"
                      role="group"
                      aria-label={t("runScript.days")}
                    >
                      {ALL_DAYS.map((day) => (
                        <Button
                          key={day}
                          type="button"
                          size="sm"
                          variant={days.includes(day) ? "default" : "soft"}
                          aria-pressed={days.includes(day)}
                          className="h-7 px-2 text-xs"
                          onClick={() => toggleDay(day)}
                        >
                          {weekdayNames[day]}
                        </Button>
                      ))}
                    </div>
                  </>
                )}
                <Label className="flex items-center gap-2 font-normal">
                  <Checkbox
                    checked={customCron}
                    onCheckedChange={(checked) => {
                      if (checked) setCron(cronFor(time, days));
                      setCustomCron(checked === true);
                    }}
                  />
                  {t("runScript.useCron")}
                </Label>
                <p className="text-xs text-muted-foreground">
                  {t("runScript.timezone", { zone })}
                </p>
              </div>
            )}

            <div className="flex items-center gap-2">
              <Label htmlFor="run-script-concurrency">
                {t("runScript.concurrency")}
              </Label>
              <Input
                id="run-script-concurrency"
                type="number"
                min={1}
                max={10}
                value={concurrency}
                onChange={(e) =>
                  setConcurrency(
                    Math.min(10, Math.max(1, Number(e.target.value) || 1)),
                  )
                }
                className="w-20"
              />
            </div>
            <Label className="flex items-center gap-2 font-normal">
              <Checkbox
                checked={stopAfter}
                onCheckedChange={(checked) => setStopAfter(checked === true)}
              />
              {t("runScript.stopAfter")}
            </Label>

            {scriptSchedules.length > 0 && (
              <div className="space-y-2">
                <Label>{t("runScript.schedules")}</Label>
                <ul className="space-y-1">
                  {scriptSchedules.map((schedule) => (
                    <li
                      key={schedule.id}
                      className="flex items-center gap-2 rounded-md bg-foreground/5 px-2 py-1.5 text-xs"
                    >
                      <AnimatedSwitch
                        checked={schedule.enabled}
                        onCheckedChange={(checked) =>
                          void setEnabled(schedule, checked)
                        }
                        aria-label={t("runScript.enabled")}
                      />
                      <div className="min-w-0 flex-1">
                        <div className="font-mono">{schedule.cron}</div>
                        <div
                          className={cn(
                            "truncate text-muted-foreground",
                            schedule.last_error && "text-destructive",
                          )}
                        >
                          {t("runScript.scheduleProfiles", {
                            count: schedule.profile_ids.length,
                          })}
                          {schedule.next_fire_at
                            ? ` · ${t("runScript.next", {
                                when: formatAt(schedule.next_fire_at),
                              })}`
                            : ""}
                          {schedule.last_error
                            ? ` · ${translateBackendError(
                                t,
                                JSON.stringify({ code: schedule.last_error }),
                              )}`
                            : ""}
                        </div>
                      </div>
                      <Button
                        type="button"
                        size="icon"
                        variant="subtle"
                        className="size-7"
                        aria-label={t("runScript.deleteSchedule")}
                        onClick={() => void remove(schedule)}
                      >
                        <LuTrash2 className="size-3.5" />
                      </Button>
                    </li>
                  ))}
                </ul>
              </div>
            )}
          </div>
        )}

        <DialogFooter>
          <Button variant="outline" onClick={onClose}>
            {t("common.buttons.cancel")}
          </Button>
          <LoadingButton
            isLoading={busy}
            disabled={!scriptId || profileIds.length === 0}
            onClick={() => void handleSubmit()}
          >
            {mode === "now" ? t("runScript.runNow") : t("runScript.save")}
          </LoadingButton>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
