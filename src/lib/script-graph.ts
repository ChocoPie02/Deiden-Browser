/**
 * The stored shape of a local script (`src-tauri/src/script_builder/model.rs`)
 * and how the editor draws it.
 *
 * Kept free of runtime imports so `script-graph.test.mjs` can load it
 * directly.
 */

export type NodeType =
  | "start"
  | "navigate"
  | "click"
  | "type"
  | "wait_for"
  | "sleep"
  | "if_else"
  | "loop"
  | "try_catch"
  | "set_var"
  | "extract"
  | "press_key"
  | "scroll"
  | "screenshot"
  | "hold"
  | "totp_code"
  | "sub_flow";

export interface ScriptNodeKind {
  type: NodeType;
  [field: string]: unknown;
}

export interface ScriptNode {
  id: string;
  kind: ScriptNodeKind;
  label?: string;
  position: { x: number; y: number };
  disabled?: boolean;
  continue_on_error?: boolean;
  timeout_ms?: number;
}

export interface ScriptEdge {
  id: string;
  source: string;
  source_handle?: string;
  target: string;
}

export interface ScriptInputParam {
  key: string;
  kind: string;
  required?: boolean;
  description?: string;
}

export interface ScriptGraph {
  id: string;
  schema_version: number;
  name: string;
  description?: string;
  tags: string[];
  inputs: ScriptInputParam[];
  nodes: ScriptNode[];
  edges: ScriptEdge[];
  created_at: number;
  updated_at: number;
}

export interface ScriptSummary {
  id: string;
  name: string;
  description?: string;
  tags: string[];
  node_count: number;
  inputs: string[];
  updated_at: number;
}

export interface ScriptIssue {
  code: string;
  node_id?: string;
  edge_id?: string;
  message: string;
}

export interface ScriptReport {
  valid: boolean;
  errors: ScriptIssue[];
  warnings: ScriptIssue[];
}

export const NEXT = "next";
export const ERROR = "error";

/** The handles a node of each type may leave by, in drawing order. */
export function outputHandles(type: NodeType): string[] {
  switch (type) {
    case "if_else":
      return ["true", "false", ERROR];
    case "loop":
      return ["loop_body", "loop_done", ERROR];
    case "try_catch":
      return ["try", "catch", NEXT];
    case "start":
      return [NEXT];
    default:
      return [NEXT, ERROR];
  }
}

export function edgeHandle(edge: ScriptEdge): string {
  return edge.source_handle ?? NEXT;
}

const COLUMN = 260;
const ROW = 120;

/**
 * Where to draw each node. Stored positions win; a script whose nodes all sit
 * at the origin (an AI wrote it and placed nothing) is laid out in columns by
 * its distance from the start, rows in the order the edges reach them.
 */
export function layoutPositions(
  graph: Pick<ScriptGraph, "nodes" | "edges">,
): Map<string, { x: number; y: number }> {
  const positions = new Map<string, { x: number; y: number }>();
  const placed = graph.nodes.some(
    (node) => node.position.x !== 0 || node.position.y !== 0,
  );
  if (placed) {
    for (const node of graph.nodes) positions.set(node.id, node.position);
    return positions;
  }

  const ids = new Set(graph.nodes.map((node) => node.id));
  const next = new Map<string, string[]>();
  for (const edge of graph.edges) {
    if (!ids.has(edge.source) || !ids.has(edge.target)) continue;
    const list = next.get(edge.source) ?? [];
    list.push(edge.target);
    next.set(edge.source, list);
  }

  const depth = new Map<string, number>();
  const roots = graph.nodes.filter((node) => node.kind.type === "start");
  const queue = (roots.length ? roots : graph.nodes.slice(0, 1)).map(
    (node) => node.id,
  );
  for (const id of queue) depth.set(id, 0);
  while (queue.length) {
    const id = queue.shift() as string;
    const d = depth.get(id) as number;
    for (const target of next.get(id) ?? []) {
      if (depth.has(target)) continue;
      depth.set(target, d + 1);
      queue.push(target);
    }
  }

  let deepest = Math.max(-1, ...depth.values());
  for (const node of graph.nodes) {
    if (!depth.has(node.id)) depth.set(node.id, ++deepest);
  }

  const rows = new Map<number, number>();
  for (const node of graph.nodes) {
    const column = depth.get(node.id) as number;
    const row = rows.get(column) ?? 0;
    rows.set(column, row + 1);
    positions.set(node.id, { x: column * COLUMN, y: row * ROW });
  }
  return positions;
}

/** The node ids and edge ids a report names, by severity. */
export function issueTargets(report: ScriptReport | null): {
  nodeErrors: Set<string>;
  nodeWarnings: Set<string>;
  edgeErrors: Set<string>;
} {
  const nodeErrors = new Set<string>();
  const nodeWarnings = new Set<string>();
  const edgeErrors = new Set<string>();
  for (const issue of report?.errors ?? []) {
    if (issue.node_id) nodeErrors.add(issue.node_id);
    if (issue.edge_id) edgeErrors.add(issue.edge_id);
  }
  for (const issue of report?.warnings ?? []) {
    if (issue.node_id) nodeWarnings.add(issue.node_id);
  }
  return { nodeErrors, nodeWarnings, edgeErrors };
}

/**
 * A short, untranslated detail of what a node does (a URL, a selector, a
 * duration) for its card; the node's type name is translated by the caller.
 */
export function nodeDetail(kind: ScriptNodeKind): string {
  const target = kind.target as
    | { selector?: string; locator?: Record<string, unknown> }
    | undefined;
  const targetText = () => {
    if (!target) return "";
    if (target.selector) return target.selector;
    const locator = target.locator ?? {};
    const role = typeof locator.role === "string" ? locator.role : "";
    const name = ["name", "nameContains", "text", "textContains"]
      .map((key) => locator[key])
      .find((value) => typeof value === "string") as string | undefined;
    return [role, name ? `"${name}"` : ""].filter(Boolean).join(" ");
  };
  switch (kind.type) {
    case "navigate":
      return String(kind.url ?? "");
    case "click":
    case "hold":
      return targetText();
    case "type":
      return `${targetText()} ← ${String(kind.text ?? "")}`.trim();
    case "sleep":
      return `${kind.min_ms}–${kind.max_ms} ms`;
    case "set_var":
      return `vars.${String(kind.name ?? "")}`;
    case "extract":
    case "totp_code":
      return `vars.${String(kind.into ?? "")}`;
    case "press_key": {
      const modifiers = Array.isArray(kind.modifiers) ? kind.modifiers : [];
      return [...modifiers, kind.key].join("+");
    }
    case "scroll":
      return `${String(kind.direction ?? "down")} ×${String(kind.pages ?? 1)}`;
    case "sub_flow":
      return String(kind.script_id ?? "");
    case "loop": {
      const over = (kind.over ?? {}) as Record<string, unknown>;
      if (over.mode === "count") return `×${String(over.times ?? "")}`;
      if (over.mode === "for_each" && Array.isArray(over.items))
        return `${over.items.length} ×`;
      return "";
    }
    default:
      return "";
  }
}

/** Node types the palette offers, in palette order. */
export const PALETTE: NodeType[] = [
  "navigate",
  "click",
  "type",
  "wait_for",
  "sleep",
  "press_key",
  "scroll",
  "hold",
  "extract",
  "set_var",
  "totp_code",
  "screenshot",
  "if_else",
  "loop",
  "try_catch",
  "sub_flow",
];

/** A new node's fields: a valid shape the person fills in. */
export function defaultKind(type: NodeType): ScriptNodeKind {
  const blankTarget = { selector: "" };
  switch (type) {
    case "navigate":
      return { type, url: "https://" };
    case "click":
      return { type, target: blankTarget };
    case "type":
      return { type, target: blankTarget, text: "", clear_first: true };
    case "wait_for":
      return { type, condition: { text: "" } };
    case "sleep":
      return { type, min_ms: 500, max_ms: 1500 };
    case "if_else":
      return { type, condition: { kind: "text", text: "" } };
    case "loop":
      return { type, over: { mode: "count", times: 3 } };
    case "set_var":
      return { type, name: "value", value: { kind: "text", text: "" } };
    case "extract":
      return { type, source: "title", into: "title" };
    case "press_key":
      return { type, key: "Enter", modifiers: [] };
    case "scroll":
      return { type, direction: "down", pages: 1 };
    case "screenshot":
      return { type, full_page: false };
    case "hold":
      return { type, target: blankTarget, duration_ms: 3000 };
    case "totp_code":
      return { type, label: "", into: "code" };
    case "sub_flow":
      return { type, script_id: "" };
    default:
      return { type };
  }
}

const NODE_FIELDS = new Set([
  "id",
  "label",
  "position",
  "disabled",
  "continue_on_error",
  "timeout_ms",
]);

/**
 * The backend stores a node's kind flat on the node (`{ id, type, url, ... }`);
 * the editor keeps it under `kind`. A node already in the editor's shape is
 * kept as it is.
 */
export function fromStored(graph: ScriptGraph): ScriptGraph {
  const nodes = (graph.nodes ?? []).map((raw) => {
    const stored = raw as unknown as Record<string, unknown>;
    if (stored.kind && typeof stored.kind === "object") return raw;
    const node: Record<string, unknown> = {};
    const kind: Record<string, unknown> = {};
    for (const [key, value] of Object.entries(stored)) {
      (NODE_FIELDS.has(key) ? node : kind)[key] = value;
    }
    return { ...node, kind } as unknown as ScriptNode;
  });
  return {
    ...graph,
    tags: graph.tags ?? [],
    inputs: graph.inputs ?? [],
    nodes,
    edges: graph.edges ?? [],
  };
}

/** The editor's script in the shape the backend reads. */
export function toStored(graph: ScriptGraph): Record<string, unknown> {
  return {
    ...graph,
    nodes: graph.nodes.map(({ kind, ...node }) => ({ ...kind, ...node })),
  };
}

/** A script with only its start node, not yet saved (empty id). */
export function blankScript(name: string): ScriptGraph {
  return {
    id: "",
    schema_version: 1,
    name,
    tags: [],
    inputs: [],
    nodes: [{ id: "start", kind: { type: "start" }, position: { x: 0, y: 0 } }],
    edges: [],
    created_at: 0,
    updated_at: 0,
  };
}

function freeId(taken: Set<string>, base: string): string {
  for (let n = 1; ; n++) {
    const id = `${base}_${n}`;
    if (!taken.has(id)) return id;
  }
}

export function addNode(
  graph: ScriptGraph,
  type: NodeType,
  position: { x: number; y: number },
): { graph: ScriptGraph; id: string } {
  const id = freeId(new Set(graph.nodes.map((node) => node.id)), type);
  return {
    id,
    graph: {
      ...graph,
      nodes: [...graph.nodes, { id, kind: defaultKind(type), position }],
    },
  };
}

/**
 * Join `source`'s `handle` to `target`. A handle leads to one node, so an
 * edge already leaving by it is replaced.
 */
export function connect(
  graph: ScriptGraph,
  source: string,
  handle: string,
  target: string,
): ScriptGraph {
  if (source === target) return graph;
  const edges = graph.edges.filter(
    (edge) => !(edge.source === source && edgeHandle(edge) === handle),
  );
  const id = freeId(new Set(graph.edges.map((edge) => edge.id)), "e");
  edges.push({
    id,
    source,
    ...(handle === NEXT ? {} : { source_handle: handle }),
    target,
  });
  return { ...graph, edges };
}

/** Remove nodes (with every edge that touches them) and edges. */
export function removeElements(
  graph: ScriptGraph,
  nodeIds: Iterable<string>,
  edgeIds: Iterable<string> = [],
): ScriptGraph {
  const nodes = new Set(nodeIds);
  const edges = new Set(edgeIds);
  return {
    ...graph,
    nodes: graph.nodes.filter((node) => !nodes.has(node.id)),
    edges: graph.edges.filter(
      (edge) =>
        !edges.has(edge.id) &&
        !nodes.has(edge.source) &&
        !nodes.has(edge.target),
    ),
  };
}

export function updateNode(
  graph: ScriptGraph,
  id: string,
  patch: Partial<Omit<ScriptNode, "id">>,
): ScriptGraph {
  return {
    ...graph,
    nodes: graph.nodes.map((node) =>
      node.id === id ? { ...node, ...patch } : node,
    ),
  };
}

/** Stores every node's drawn position, so a laid-out script keeps its look. */
export function withPositions(
  graph: ScriptGraph,
  positions: Map<string, { x: number; y: number }>,
): ScriptGraph {
  return {
    ...graph,
    nodes: graph.nodes.map((node) => ({
      ...node,
      position: positions.get(node.id) ?? node.position,
    })),
  };
}

const INPUT_NAMESPACE: Record<string, string> = {
  var: "vars",
  secret: "secrets",
  row: "row",
};

/**
 * The tokens a text field of this script can use: its declared inputs, the
 * values its nodes store, the profile's fields and, inside loops, the
 * iteration.
 */
export function tokenSuggestions(graph: ScriptGraph): string[] {
  const tokens = new Set<string>();
  for (const input of graph.inputs) {
    const namespace = INPUT_NAMESPACE[input.kind];
    if (namespace && input.key) tokens.add(`{{${namespace}.${input.key}}}`);
  }
  for (const node of graph.nodes) {
    const kind = node.kind;
    const stored =
      kind.type === "set_var"
        ? kind.name
        : kind.type === "extract" || kind.type === "totp_code"
          ? kind.into
          : undefined;
    if (typeof stored === "string" && stored) tokens.add(`{{vars.${stored}}}`);
  }
  tokens.add("{{profile.name}}");
  tokens.add("{{profile.id}}");
  if (graph.nodes.some((node) => node.kind.type === "loop")) {
    tokens.add("{{loop.index}}");
    tokens.add("{{loop.item}}");
  }
  return [...tokens];
}

export type RunStatus =
  | "succeeded"
  | "failed"
  | "cancelled"
  | "step_limit"
  | "breakpoint"
  | "invalid";

export type StepStatus = "ok" | "failed" | "skipped";

export interface StepTrace {
  node_id: string;
  kind: NodeType;
  status: StepStatus;
  duration_ms: number;
  error?: { code: string; message: string };
  followed?: string;
  iteration?: number;
  caught_by?: string;
  artifact?: string;
  sub_run?: RunTrace;
}

export interface RunTrace {
  script_id: string;
  status: RunStatus;
  steps: StepTrace[];
  error?: { code: string; message: string };
  duration_ms: number;
  validation?: ScriptReport;
}

/**
 * What a run left on the canvas: each node's last status, and the edges it
 * followed (`source` + handle), drawn animated.
 */
export function traceMarks(trace: RunTrace | null): {
  nodes: Map<string, StepStatus>;
  followed: Set<string>;
} {
  const nodes = new Map<string, StepStatus>();
  const followed = new Set<string>();
  for (const step of trace?.steps ?? []) {
    nodes.set(step.node_id, step.status);
    if (step.followed) followed.add(`${step.node_id}|${step.followed}`);
  }
  return { nodes, followed };
}
