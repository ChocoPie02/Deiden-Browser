import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { type ReactNode, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { LuCheck, LuServer } from "react-icons/lu";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import type { SyncSettings } from "@/types";

export interface GuideStep {
  id: string;
  title: string;
  body: string;
  done?: boolean;
  actions: ReactNode;
}

/** The host of the device's own sync server, or null when none is set. */
export function useSyncServerHost(enabled: boolean): string | null | undefined {
  const [host, setHost] = useState<string | null | undefined>(undefined);
  useEffect(() => {
    if (!enabled) return;
    let alive = true;
    const read = async () => {
      try {
        const settings = await invoke<SyncSettings>("get_sync_settings");
        const url = settings.sync_server_url;
        if (!alive) return;
        if (!url || !settings.sync_token) {
          setHost(null);
          return;
        }
        try {
          setHost(new URL(url).host || url);
        } catch {
          setHost(url);
        }
      } catch {
        if (alive) setHost(null);
      }
    };
    void read();
    const unlisten = listen("sync-source-changed", () => {
      void read();
    });
    return () => {
      alive = false;
      void unlisten.then((stop) => stop());
    };
  }, [enabled]);
  return host;
}

/** The first step of every guide: connect this device to its own server. */
export function useServerStep(
  enabled: boolean,
  onOpenServer: () => void,
): GuideStep {
  const { t } = useTranslation();
  const host = useSyncServerHost(enabled);
  return {
    id: "server",
    title: t("selfHostGuide.serverTitle"),
    body: host
      ? t("selfHostGuide.serverDone", { host })
      : t("selfHostGuide.serverBody"),
    done: Boolean(host),
    actions: (
      <Button
        size="sm"
        variant={host ? "soft" : "default"}
        data-testid="guide-open-server"
        className="h-8 gap-1.5 rounded-lg text-xs"
        onClick={onOpenServer}
      >
        <LuServer className="size-3.5" />
        {t("selfHostGuide.serverAction")}
      </Button>
    ),
  };
}

/**
 * A short numbered walkthrough in place of a page that has nothing to show
 * yet. The step after the last finished one is the current one.
 */
export function SetupGuide({
  testId,
  icon,
  title,
  body,
  steps,
}: {
  testId: string;
  icon: ReactNode;
  title: string;
  body: string;
  steps: GuideStep[];
}) {
  const { t } = useTranslation();
  const current = steps.findIndex((step) => !step.done);
  return (
    <section
      data-testid={testId}
      aria-label={title}
      className="flex min-h-0 flex-1 flex-col items-center justify-center gap-3 overflow-y-auto px-4 py-10"
    >
      <span
        aria-hidden="true"
        className="grid size-12 place-items-center rounded-2xl bg-foreground/5 text-muted-foreground [&>svg]:size-5"
      >
        {icon}
      </span>
      <h3 className="text-sm font-medium text-foreground">{title}</h3>
      <p className="max-w-md text-center text-xs leading-relaxed text-muted-foreground">
        {body}
      </p>
      <ol className="mt-2 flex w-full max-w-lg flex-col gap-2">
        {steps.map((step, index) => {
          const active = index === current;
          return (
            <li
              key={step.id}
              data-step={step.id}
              data-done={step.done ? "true" : "false"}
              className={cn(
                "flex gap-3 rounded-xl px-4 py-3 text-left",
                active ? "bg-primary/10" : "bg-foreground/5",
              )}
            >
              <span
                className={cn(
                  "grid size-6 shrink-0 place-items-center rounded-full text-[11px] font-semibold tabular-nums",
                  step.done
                    ? "bg-success text-success-foreground"
                    : active
                      ? "bg-primary text-primary-foreground"
                      : "bg-foreground/10 text-muted-foreground",
                )}
              >
                {step.done ? (
                  <LuCheck
                    className="size-3.5"
                    aria-label={t("selfHostGuide.stepDone")}
                  />
                ) : (
                  index + 1
                )}
              </span>
              <div className="min-w-0 flex-1">
                <p className="text-sm font-medium text-foreground">
                  {step.title}
                </p>
                <p className="mt-0.5 text-xs leading-relaxed text-muted-foreground">
                  {step.body}
                </p>
                <div className="mt-2 flex flex-wrap gap-2">{step.actions}</div>
              </div>
            </li>
          );
        })}
      </ol>
    </section>
  );
}
