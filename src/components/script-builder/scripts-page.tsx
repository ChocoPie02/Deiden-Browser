import { invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { LuCircleDot, LuPlus, LuTrash2, LuWorkflow } from "react-icons/lu";
import { RecipeRecorder } from "@/components/agent-recipe-recorder";
import { DeleteConfirmationDialog } from "@/components/delete-confirmation-dialog";
import { EntityEmptyState } from "@/components/entity-empty-state";
import {
  AnimatedTabs,
  AnimatedTabsList,
  AnimatedTabsTrigger,
} from "@/components/ui/animated-tabs";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { FOCUS_RING } from "@/components/ui/focus-ring";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { translateBackendError } from "@/lib/backend-errors";
import type { RecipeStep } from "@/lib/recipes";
import {
  addNode,
  blankScript,
  connect,
  fromStored,
  layoutPositions,
  type NodeType,
  PALETTE,
  type RunTrace,
  removeElements,
  type ScriptGraph,
  type ScriptReport,
  type ScriptSummary,
  tokenSuggestions,
  toStored,
  updateNode,
  withPositions,
} from "@/lib/script-graph";
import { showErrorToast } from "@/lib/toast-utils";
import { cn } from "@/lib/utils";
import type { BrowserProfile } from "@/types";
import { type CanvasEdits, ScriptCanvas } from "./script-canvas";
import { ScriptDebugPanel } from "./script-debug-panel";
import { NodeInspector, ScriptSettings } from "./script-inspector";

const AUTOSAVE_MS = 600;

interface Saved {
  script: ScriptGraph;
  validation: ScriptReport;
}

interface ScriptsPageProps {
  isOpen: boolean;
  onClose: () => void;
  subPage?: boolean;
  profiles: BrowserProfile[];
  runningProfiles: Set<string>;
}

/** Draws once with stored positions, so later drags never collapse the rest. */
function placed(graph: ScriptGraph): ScriptGraph {
  return withPositions(graph, layoutPositions(graph));
}

export function ScriptsPage({
  isOpen,
  onClose,
  subPage,
  profiles,
  runningProfiles,
}: ScriptsPageProps) {
  const { t, i18n } = useTranslation();
  const [scripts, setScripts] = useState<ScriptSummary[] | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [graph, setGraph] = useState<ScriptGraph | null>(null);
  const [report, setReport] = useState<ScriptReport | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [nodeId, setNodeId] = useState<string | null>(null);
  const [deleteOpen, setDeleteOpen] = useState(false);
  const [side, setSide] = useState<"edit" | "debug">("edit");
  const [trace, setTrace] = useState<RunTrace | null>(null);
  const [recordOpen, setRecordOpen] = useState(false);
  // The edit the autosave has not written yet.
  const pending = useRef<ScriptGraph | null>(null);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);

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

  const save = useCallback(
    async (script: ScriptGraph) => {
      try {
        const saved = await invoke<Saved>("save_script", {
          script: toStored(script),
        });
        setReport(saved.validation);
        setScripts((list) =>
          (list ?? []).map((item) =>
            item.id === saved.script.id
              ? {
                  ...item,
                  name: saved.script.name,
                  node_count: saved.script.nodes.length,
                  updated_at: saved.script.updated_at,
                }
              : item,
          ),
        );
        return saved;
      } catch (err) {
        showErrorToast(translateBackendError(t, err));
        return null;
      }
    },
    [t],
  );

  const flush = useCallback(async () => {
    if (timer.current) clearTimeout(timer.current);
    timer.current = null;
    const script = pending.current;
    pending.current = null;
    if (script) await save(script);
  }, [save]);

  const edit = useCallback(
    (change: (current: ScriptGraph) => ScriptGraph) => {
      setGraph((current) => {
        if (!current) return current;
        const next = change(current);
        pending.current = next;
        if (timer.current) clearTimeout(timer.current);
        timer.current = setTimeout(() => {
          void flush();
        }, AUTOSAVE_MS);
        return next;
      });
    },
    [flush],
  );

  useEffect(() => {
    if (isOpen) void loadList();
    return () => {
      void flush();
    };
  }, [isOpen, loadList, flush]);

  useEffect(() => {
    void flush();
    setNodeId(null);
    setTrace(null);
    if (!selectedId) {
      setGraph(null);
      setReport(null);
      return;
    }
    let cancelled = false;
    void (async () => {
      try {
        const stored = await invoke<ScriptGraph>("get_script", {
          scriptId: selectedId,
        });
        const checked = await invoke<ScriptReport>("validate_script", {
          script: stored,
        });
        const script = fromStored(stored);
        if (cancelled) return;
        setGraph(placed(script));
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
  }, [selectedId, t, flush]);

  const createScript = async () => {
    await flush();
    const saved = await save(blankScript(t("scripts.newName")));
    if (!saved) return;
    await loadList();
    setSelectedId(saved.script.id);
  };

  const saveRecording = async (steps: RecipeStep[]) => {
    await flush();
    try {
      const saved = await invoke<Saved>("save_recording_as_script", {
        name: t("scripts.recordedName"),
        steps,
      });
      setRecordOpen(false);
      await loadList();
      setSelectedId(saved.script.id);
    } catch (err) {
      showErrorToast(translateBackendError(t, err));
    }
  };

  const deleteScript = async () => {
    if (!selectedId) return;
    if (timer.current) clearTimeout(timer.current);
    pending.current = null;
    try {
      await invoke("delete_script", { scriptId: selectedId });
      setSelectedId(null);
      await loadList();
    } catch (err) {
      showErrorToast(translateBackendError(t, err));
    } finally {
      setDeleteOpen(false);
    }
  };

  const edits: CanvasEdits = useMemo(
    () => ({
      onMove: (id, position) => {
        edit((current) => updateNode(current, id, { position }));
      },
      onConnect: (source, handle, target) => {
        edit((current) => connect(current, source, handle, target));
      },
      onRemove: (nodeIds, edgeIds) => {
        edit((current) => removeElements(current, nodeIds, edgeIds));
        setNodeId((current) =>
          current && nodeIds.includes(current) ? null : current,
        );
      },
      onSelect: setNodeId,
    }),
    [edit],
  );

  const addFromPalette = (type: NodeType) => {
    edit((current) => {
      const lowest = Math.max(
        0,
        ...current.nodes.map((node) => node.position.y),
      );
      const added = addNode(current, type, { x: 0, y: lowest + 140 });
      setNodeId(added.id);
      return added.graph;
    });
  };

  const tokens = useMemo(() => (graph ? tokenSuggestions(graph) : []), [graph]);
  const selectedNode = graph?.nodes.find((node) => node.id === nodeId) ?? null;
  const issues = report ? [...report.errors, ...report.warnings] : [];

  const updated = (seconds: number) =>
    new Date(seconds * 1000).toLocaleString(i18n.language, {
      dateStyle: "medium",
      timeStyle: "short",
    });

  return (
    <Dialog open={isOpen} onOpenChange={onClose} subPage={subPage}>
      <DialogContent className="flex max-h-[85vh] max-w-[min(90rem,calc(100%-4rem))] flex-col">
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
          <div className="flex shrink-0 items-center gap-2">
            {subPage && (
              <p className="flex-1 text-xs text-muted-foreground">
                {t("scripts.description")}
              </p>
            )}
            <Button
              data-slot="script-record"
              size="sm"
              variant="soft"
              className="ml-auto"
              onClick={() => {
                setRecordOpen(true);
              }}
            >
              <LuCircleDot className="size-4" />
              {t("scripts.record")}
            </Button>
            <Button
              data-slot="script-new"
              size="sm"
              variant="soft"
              onClick={() => {
                void createScript();
              }}
            >
              <LuPlus className="size-4" />
              {t("scripts.newScript")}
            </Button>
          </div>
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
                className="flex w-56 shrink-0 flex-col gap-1 overflow-y-auto"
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

              {graph && (
                <div className="flex min-h-0 min-w-0 flex-1 flex-col gap-2">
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
                    <div className="ml-auto flex items-center gap-1">
                      <Select
                        value=""
                        onValueChange={(type) => {
                          addFromPalette(type as NodeType);
                        }}
                      >
                        <SelectTrigger
                          data-slot="script-palette"
                          size="sm"
                          className="w-40"
                          aria-label={t("scripts.addNode")}
                        >
                          <SelectValue placeholder={t("scripts.addNode")} />
                        </SelectTrigger>
                        <SelectContent>
                          {PALETTE.map((type) => (
                            <SelectItem key={type} value={type}>
                              {t(`scripts.nodes.${type}`)}
                            </SelectItem>
                          ))}
                        </SelectContent>
                      </Select>
                      <Button
                        data-slot="script-delete"
                        size="icon"
                        variant="subtle"
                        aria-label={t("scripts.deleteScript")}
                        onClick={() => {
                          setDeleteOpen(true);
                        }}
                      >
                        <LuTrash2 className="size-4" />
                      </Button>
                    </div>
                  </div>
                  <div className="flex min-h-0 flex-1 gap-3">
                    <div className="min-h-0 min-w-0 flex-1">
                      <ScriptCanvas
                        graph={graph}
                        report={report}
                        edits={edits}
                        selectedId={nodeId}
                        trace={trace}
                      />
                    </div>
                    <aside
                      data-slot="script-inspector"
                      aria-label={t("scripts.inspector.title")}
                      className="flex w-72 shrink-0 flex-col gap-4 overflow-y-auto"
                    >
                      <AnimatedTabs
                        value={side}
                        onValueChange={(value) => {
                          setSide(value as "edit" | "debug");
                        }}
                      >
                        <AnimatedTabsList>
                          <AnimatedTabsTrigger value="edit">
                            {t("scripts.tabs.edit")}
                          </AnimatedTabsTrigger>
                          <AnimatedTabsTrigger
                            value="debug"
                            data-slot="script-debug-tab"
                          >
                            {t("scripts.tabs.debug")}
                          </AnimatedTabsTrigger>
                        </AnimatedTabsList>
                      </AnimatedTabs>
                      {side === "debug" && (
                        <ScriptDebugPanel
                          graph={graph}
                          profiles={profiles}
                          runningProfiles={runningProfiles}
                          breakpointId={nodeId}
                          trace={trace}
                          onTrace={setTrace}
                          beforeRun={flush}
                          onSelectNode={setNodeId}
                        />
                      )}
                      {side === "edit" && selectedNode && (
                        <NodeInspector
                          key={selectedNode.id}
                          node={selectedNode}
                          tokens={tokens}
                          onChange={(patch) => {
                            edit((current) =>
                              updateNode(current, selectedNode.id, patch),
                            );
                          }}
                        />
                      )}
                      {side === "edit" && !selectedNode && (
                        <ScriptSettings
                          graph={graph}
                          onChange={(patch) => {
                            edit((current) => ({ ...current, ...patch }));
                          }}
                        />
                      )}
                      {issues.length > 0 && (
                        <div
                          data-slot="script-issues"
                          className="flex flex-col gap-1"
                        >
                          <span className="text-sm font-medium">
                            {t("scripts.issuesTitle")}
                          </span>
                          {issues.map((issue, index) => (
                            <button
                              key={index}
                              type="button"
                              disabled={!issue.node_id}
                              onClick={() => {
                                if (issue.node_id) setNodeId(issue.node_id);
                              }}
                              className={cn(
                                "rounded px-1.5 py-1 text-left text-xs hover:bg-foreground/5 disabled:cursor-default",
                                report?.errors.includes(issue)
                                  ? "text-destructive"
                                  : "text-warning-text",
                                FOCUS_RING,
                              )}
                            >
                              {t(`scripts.issues.${issue.code}`)}
                              {issue.node_id && (
                                <span className="ml-1 font-mono text-muted-foreground">
                                  {issue.node_id}
                                </span>
                              )}
                            </button>
                          ))}
                        </div>
                      )}
                    </aside>
                  </div>
                </div>
              )}
            </div>
          )}
        </div>
      </DialogContent>
      <Dialog open={recordOpen} onOpenChange={setRecordOpen}>
        <DialogContent className="max-w-lg">
          <DialogHeader>
            <DialogTitle>{t("scripts.recordTitle")}</DialogTitle>
            <DialogDescription>
              {t("scripts.recordDescription", {
                token: "{{secrets.password}}",
              })}
            </DialogDescription>
          </DialogHeader>
          <RecipeRecorder
            profiles={profiles}
            onRecorded={(steps) => {
              void saveRecording(steps);
            }}
          />
        </DialogContent>
      </Dialog>
      <DeleteConfirmationDialog
        isOpen={deleteOpen}
        onClose={() => {
          setDeleteOpen(false);
        }}
        onConfirm={deleteScript}
        title={t("scripts.deleteTitle")}
        description={t("scripts.deleteDescription", {
          name: graph?.name ?? "",
        })}
        confirmButtonText={t("common.buttons.delete")}
      />
    </Dialog>
  );
}
