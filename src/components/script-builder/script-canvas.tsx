import "@xyflow/react/dist/style.css";
import {
  Background,
  Controls,
  type Edge,
  Handle,
  type Node,
  type NodeProps,
  Position,
  ReactFlow,
} from "@xyflow/react";
import { useMemo } from "react";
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
  type ScriptGraph,
  type ScriptReport,
} from "@/lib/script-graph";
import { cn } from "@/lib/utils";

type ScriptNodeData = {
  type: NodeType;
  label?: string;
  detail: string;
  handles: string[];
  disabled: boolean;
  issue: "error" | "warning" | null;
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
      className={cn(
        "w-52 rounded-md border bg-card px-3 py-2 text-card-foreground shadow-sm",
        selected ? "border-primary" : "border-border",
        data.issue === "error" && "border-destructive",
        data.issue === "warning" && "border-warning",
        data.disabled && "opacity-50",
        branches && "pr-14",
      )}
      style={{ minHeight: data.handles.length * 18 + 16 }}
    >
      {data.type !== "start" && (
        <Handle
          type="target"
          position={Position.Left}
          isConnectable={false}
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
              isConnectable={false}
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

export function ScriptCanvas({
  graph,
  report,
}: {
  graph: ScriptGraph;
  report: ScriptReport | null;
}) {
  const { t } = useTranslation();

  const { nodes, edges } = useMemo(() => {
    const positions = layoutPositions(graph);
    const targets = issueTargets(report);
    const nodes: ScriptFlowNode[] = graph.nodes.map((node) => ({
      id: node.id,
      type: "script",
      position: positions.get(node.id) ?? node.position,
      draggable: false,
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
      },
    }));
    const edges: Edge[] = graph.edges.map((edge) => {
      const handle = edgeHandle(edge);
      return {
        id: edge.id,
        source: edge.source,
        sourceHandle: handle,
        target: edge.target,
        className: cn(
          handle === ERROR && "script-edge-error",
          targets.edgeErrors.has(edge.id) && "script-edge-invalid",
        ),
      };
    });
    return { nodes, edges };
  }, [graph, report]);

  return (
    <div
      data-slot="script-canvas"
      className="script-canvas h-full min-h-64 w-full overflow-hidden rounded-md border border-border"
    >
      <ReactFlow
        nodes={nodes}
        edges={edges}
        nodeTypes={NODE_TYPES}
        nodesDraggable={false}
        nodesConnectable={false}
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
