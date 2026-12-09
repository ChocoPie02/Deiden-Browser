import "@xyflow/react/dist/style.css";
import {
  Background,
  Controls,
  type Edge,
  Handle,
  type Node,
  type NodeChangeset,
  type NodeProps,
  type OnConnect,
  Position,
  ReactFlow,
} from "@xyflow/react";
import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  ERROR,
  edgeHandle,
  issueTargets,
  layoutPositions,
  NEXT,
  type NodeType,
  nodeDetail,
  outputHandles,
  type RunTrace,
  type ScriptGraph,
  type ScriptReport,
  type StepStatus,
  traceMarks,
} from "@/lib/script-graph";
import { cn } from "@/lib/utils";

type ScriptNodeData = {
  type: NodeType;
  label?: string;
  detail: string;
  handles: string[];
  disabled: boolean;
  issue: "error" | "warning" | null;
  editable: boolean;
  ran: StepStatus | null;
};

type ScriptFlowNode = Node<ScriptNodeData, "script">;

const HANDLE_CLASS = "!size-2 !border-0 !bg-muted-foreground";

function ScriptNodeCard({ data, selected }: NodeProps<ScriptFlowNode>) {
  const { t } = useTranslation();
  const branches = data.handles.length > 1 || data.handles[0] !== NEXT;
  return (
    <div
      data-slot="script-node"
      data-node-type={data.type}
      data-ran={data.ran ?? undefined}
      className={cn(
        "w-52 rounded-md border bg-card px-3 py-2 text-card-foreground shadow-sm",
        selected ? "border-primary" : "border-border",
        data.issue === "error" && "border-destructive",
        data.issue === "warning" && "border-warning",
        data.ran === "ok" && "ring-2 ring-success/60",
        data.ran === "failed" && "ring-2 ring-destructive/70",
        data.disabled && "opacity-50",
        branches && "pr-14",
      )}
      style={{ minHeight: data.handles.length * 18 + 16 }}
    >
      {data.type !== "start" && (
        <Handle
          type="target"
          position={Position.Left}
          isConnectable={data.editable}
          className={HANDLE_CLASS}
        />
      )}
      <div className="text-xs font-medium">
        {data.label || t(`scripts.nodes.${data.type}`)}
      </div>
      {data.label && (
        <div className="text-[11px] text-muted-foreground">
          {t(`scripts.nodes.${data.type}`)}
        </div>
      )}
      {data.detail && (
        <div className="mt-1 truncate font-mono text-[11px] text-muted-foreground">
          {data.detail}
        </div>
      )}
      {data.handles.map((handle, index) => {
        const top = `${((index + 1) * 100) / (data.handles.length + 1)}%`;
        return (
          <div key={handle}>
            <Handle
              id={handle}
              type="source"
              position={Position.Right}
              isConnectable={data.editable}
              className={cn(
                HANDLE_CLASS,
                handle === ERROR && "!bg-destructive",
              )}
              style={{ top }}
            />
            {branches && (
              <span
                className="pointer-events-none absolute right-2 -translate-y-1/2 text-[10px] text-muted-foreground"
                style={{ top }}
              >
                {t(`scripts.handles.${handle}`)}
              </span>
            )}
          </div>
        );
      })}
    </div>
  );
}

const NODE_TYPES = { script: ScriptNodeCard };

export interface CanvasEdits {
  onMove: (id: string, position: { x: number; y: number }) => void;
  onConnect: (source: string, handle: string, target: string) => void;
  onRemove: (nodeIds: string[], edgeIds: string[]) => void;
  onSelect: (nodeId: string | null) => void;
}

export function ScriptCanvas({
  graph,
  report,
  edits,
  selectedId = null,
  trace = null,
}: {
  graph: ScriptGraph;
  report: ScriptReport | null;
  /** The last debug run, drawn over the graph. */
  trace?: RunTrace | null;
  /** Without it the canvas is read-only. */
  edits?: CanvasEdits;
  selectedId?: string | null;
}) {
  const { t } = useTranslation();
  const editable = Boolean(edits);

  const derived = useMemo(() => {
    const positions = layoutPositions(graph);
    const targets = issueTargets(report);
    const marks = traceMarks(trace);
    const nodes: ScriptFlowNode[] = graph.nodes.map((node) => ({
      id: node.id,
      type: "script",
      position: positions.get(node.id) ?? node.position,
      draggable: editable,
      deletable: editable && node.kind.type !== "start",
      selected: node.id === selectedId,
      data: {
        type: node.kind.type,
        label: node.label,
        detail: nodeDetail(node.kind),
        handles: outputHandles(node.kind.type),
        disabled: node.disabled ?? false,
        issue: targets.nodeErrors.has(node.id)
          ? "error"
          : targets.nodeWarnings.has(node.id)
            ? "warning"
            : null,
        editable,
        ran: marks.nodes.get(node.id) ?? null,
      },
    }));
    const edges: Edge[] = graph.edges.map((edge) => {
      const handle = edgeHandle(edge);
      return {
        id: edge.id,
        source: edge.source,
        sourceHandle: handle,
        target: edge.target,
        deletable: editable,
        animated: marks.followed.has(`${edge.source}|${handle}`),
        className: cn(
          handle === ERROR && "script-edge-error",
          targets.edgeErrors.has(edge.id) && "script-edge-invalid",
        ),
      };
    });
    return { nodes, edges };
  }, [graph, report, editable, selectedId, trace]);

  // Drags move the drawn copy at once; the script hears of it when the drag
  // ends, so a drag is one edit.
  const [nodes, setNodes] = useState(derived.nodes);
  useEffect(() => {
    setNodes(derived.nodes);
  }, [derived.nodes]);

  const onNodesChange = (changes: NodeChangeset<ScriptFlowNode>) => {
    if (!edits) return;
    setNodes((current) => changes.applyTo(current));
    for (const change of changes.getByType("position")) {
      if (change.dragging === false && change.position) {
        edits.onMove(change.id, change.position);
      }
    }
    const removed = changes.getByType("remove").map((change) => change.id);
    if (removed.length) edits.onRemove(removed, []);
    for (const change of changes.getByType("select")) {
      if (change.selected) edits.onSelect(change.id);
    }
  };

  const onConnect: OnConnect = (connection) => {
    if (!edits || !connection.source || !connection.target) return;
    edits.onConnect(
      connection.source,
      connection.sourceHandle ?? NEXT,
      connection.target,
    );
  };

  return (
    <div
      data-slot="script-canvas"
      className="script-canvas h-full min-h-64 w-full overflow-hidden rounded-md border border-border"
    >
      <ReactFlow
        nodes={nodes}
        edges={derived.edges}
        nodeTypes={NODE_TYPES}
        onNodesChange={onNodesChange}
        onEdgesChange={(changes) => {
          const removed = changes.getByType("remove").map((c) => c.id);
          if (edits && removed.length) edits.onRemove([], removed);
        }}
        onConnect={onConnect}
        onPaneClick={() => edits?.onSelect(null)}
        nodesDraggable={editable}
        nodesConnectable={editable}
        deleteKeyCode={editable ? ["Backspace", "Delete"] : null}
        elementsSelectable
        fitView
        minZoom={0.2}
        aria-label={t("scripts.canvasLabel", { name: graph.name })}
      >
        <Background gap={16} />
        <Controls showInteractive={false} />
      </ReactFlow>
    </div>
  );
}
