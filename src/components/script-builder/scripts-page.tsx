import { invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { LuWorkflow } from "react-icons/lu";
import { EntityEmptyState } from "@/components/entity-empty-state";
import { Badge } from "@/components/ui/badge";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { FOCUS_RING } from "@/components/ui/focus-ring";
import { translateBackendError } from "@/lib/backend-errors";
import type {
  ScriptGraph,
  ScriptReport,
  ScriptSummary,
} from "@/lib/script-graph";
import { cn } from "@/lib/utils";
import { ScriptCanvas } from "./script-canvas";

interface ScriptsPageProps {
  isOpen: boolean;
  onClose: () => void;
  subPage?: boolean;
}

export function ScriptsPage({ isOpen, onClose, subPage }: ScriptsPageProps) {
  const { t, i18n } = useTranslation();
  const [scripts, setScripts] = useState<ScriptSummary[] | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [graph, setGraph] = useState<ScriptGraph | null>(null);
  const [report, setReport] = useState<ScriptReport | null>(null);
  const [error, setError] = useState<string | null>(null);

  const loadList = useCallback(async () => {
    try {
      const list = await invoke<ScriptSummary[]>("list_scripts");
      list.sort((a, b) => b.updated_at - a.updated_at);
      setScripts(list);
      setSelectedId((current) =>
        current && list.some((script) => script.id === current)
          ? current
          : (list[0]?.id ?? null),
      );
      setError(null);
    } catch (err) {
      setScripts([]);
      setError(translateBackendError(t, err));
    }
  }, [t]);

  useEffect(() => {
    if (isOpen) void loadList();
  }, [isOpen, loadList]);

  useEffect(() => {
    if (!selectedId) {
      setGraph(null);
      setReport(null);
      return;
    }
    let cancelled = false;
    void (async () => {
      try {
        const script = await invoke<ScriptGraph>("get_script", {
          scriptId: selectedId,
        });
        const checked = await invoke<ScriptReport>("validate_script", {
          script,
        });
        if (cancelled) return;
        setGraph(script);
        setReport(checked);
        setError(null);
      } catch (err) {
        if (cancelled) return;
        setGraph(null);
        setReport(null);
        setError(translateBackendError(t, err));
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [selectedId, t]);

  const updated = (seconds: number) =>
    new Date(seconds * 1000).toLocaleString(i18n.language, {
      dateStyle: "medium",
      timeStyle: "short",
    });

  return (
    <Dialog open={isOpen} onOpenChange={onClose} subPage={subPage}>
      <DialogContent className="flex max-h-[85vh] max-w-[min(80rem,calc(100%-4rem))] flex-col">
        {!subPage && (
          <DialogHeader>
            <DialogTitle>{t("scripts.title")}</DialogTitle>
            <DialogDescription>{t("scripts.description")}</DialogDescription>
          </DialogHeader>
        )}

        <div
          data-slot="scripts-page"
          className="flex min-h-0 w-full flex-1 flex-col gap-3"
        >
          {subPage && (
            <p className="shrink-0 text-xs text-muted-foreground">
              {t("scripts.description")}
            </p>
          )}
          {error && (
            <p role="alert" className="shrink-0 text-xs text-destructive">
              {error}
            </p>
          )}

          {scripts !== null && scripts.length === 0 && !error && (
            <EntityEmptyState
              entity="scripts"
              icon={LuWorkflow}
              title={t("scripts.empty.title")}
              description={t("scripts.empty.description")}
            />
          )}

          {scripts !== null && scripts.length > 0 && (
            <div className="flex min-h-0 flex-1 gap-3">
              <ul
                data-slot="scripts-list"
                aria-label={t("scripts.listLabel")}
                className="flex w-64 shrink-0 flex-col gap-1 overflow-y-auto"
              >
                {scripts.map((script) => (
                  <li key={script.id}>
                    <button
                      type="button"
                      data-script-id={script.id}
                      aria-current={script.id === selectedId}
                      onClick={() => {
                        setSelectedId(script.id);
                      }}
                      className={cn(
                        "w-full cursor-pointer rounded-md px-2 py-1.5 text-left hover:bg-foreground/5",
                        script.id === selectedId && "bg-foreground/5",
                        FOCUS_RING,
                      )}
                    >
                      <div className="truncate text-sm">{script.name}</div>
                      <div className="text-xs text-muted-foreground">
                        {t("scripts.summary", {
                          count: script.node_count,
                          date: updated(script.updated_at),
                        })}
                      </div>
                    </button>
                  </li>
                ))}
              </ul>

              <div className="flex min-h-0 min-w-0 flex-1 flex-col gap-2">
                {graph && (
                  <>
                    <div className="flex shrink-0 flex-wrap items-center gap-2">
                      <h3 className="truncate text-sm font-medium">
                        {graph.name}
                      </h3>
                      {report && (
                        <Badge
                          data-slot="script-validity"
                          variant={report.valid ? "soft" : "destructive"}
                        >
                          {report.valid
                            ? t("scripts.valid")
                            : t("scripts.invalid", {
                                count: report.errors.length,
                              })}
                        </Badge>
                      )}
                      {report && report.warnings.length > 0 && (
                        <Badge variant="outline">
                          {t("scripts.warnings", {
                            count: report.warnings.length,
                          })}
                        </Badge>
                      )}
                    </div>
                    {graph.description && (
                      <p className="shrink-0 text-xs text-muted-foreground">
                        {graph.description}
                      </p>
                    )}
                    <div className="min-h-0 flex-1">
                      <ScriptCanvas graph={graph} report={report} />
                    </div>
                  </>
                )}
              </div>
            </div>
          )}
        </div>
      </DialogContent>
    </Dialog>
  );
}
