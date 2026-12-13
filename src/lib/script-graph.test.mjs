import assert from "node:assert/strict";
import test from "node:test";
import {
  addNode,
  blankScript,
  connect,
  defaultKind,
  fromStored,
  issueTargets,
  layoutPositions,
  nodeDetail,
  outputHandles,
  PALETTE,
  removeElements,
  tokenSuggestions,
  toStored,
  traceMarks,
} from "./script-graph.ts";

const node = (id, type, x = 0, y = 0, extra = {}) => ({
  id,
  kind: { type, ...extra },
  position: { x, y },
});
const edge = (source, target, handle) => ({
  id: `${source}-${target}`,
  source,
  target,
  ...(handle ? { source_handle: handle } : {}),
});

test("stored positions are kept", () => {
  const positions = layoutPositions({
    nodes: [node("s", "start", 10, 20), node("a", "click", 300, 20)],
    edges: [edge("s", "a")],
  });
  assert.deepEqual(positions.get("a"), { x: 300, y: 20 });
});

test("a script with no positions is laid out from the start", () => {
  const positions = layoutPositions({
    nodes: [
      node("b", "click"),
      node("s", "start"),
      node("i", "if_else"),
      node("c", "click"),
      node("loose", "sleep"),
    ],
    edges: [edge("s", "i"), edge("i", "b", "true"), edge("i", "c", "false")],
  });
  assert.equal(positions.get("s").x, 0);
  assert.equal(positions.get("i").x, 260);
  assert.equal(positions.get("b").x, 520);
  assert.equal(positions.get("c").x, 520);
  assert.notEqual(positions.get("b").y, positions.get("c").y);
  assert.ok(positions.get("loose").x > 520);
});

test("branching nodes expose their handles", () => {
  assert.deepEqual(outputHandles("if_else"), ["true", "false", "error"]);
  assert.deepEqual(outputHandles("try_catch"), ["try", "catch", "next"]);
  assert.deepEqual(outputHandles("start"), ["next"]);
  assert.deepEqual(outputHandles("click"), ["next", "error"]);
});

test("issues mark their nodes and edges", () => {
  const targets = issueTargets({
    valid: false,
    errors: [
      { code: "X", node_id: "a", message: "" },
      { code: "Y", edge_id: "e", message: "" },
    ],
    warnings: [{ code: "Z", node_id: "b", message: "" }],
  });
  assert.ok(targets.nodeErrors.has("a"));
  assert.ok(targets.edgeErrors.has("e"));
  assert.ok(targets.nodeWarnings.has("b"));
  assert.equal(issueTargets(null).nodeErrors.size, 0);
});

test("node details name what a node acts on", () => {
  assert.equal(
    nodeDetail({ type: "navigate", url: "https://example.com" }),
    "https://example.com",
  );
  assert.equal(
    nodeDetail({
      type: "click",
      target: { locator: { role: "button", name: "Sign in" } },
    }),
    'button "Sign in"',
  );
  assert.equal(
    nodeDetail({ type: "press_key", key: "Enter", modifiers: ["control"] }),
    "control+Enter",
  );
  assert.equal(
    nodeDetail({ type: "loop", over: { mode: "count", times: 3 } }),
    "×3",
  );
});

test("new nodes get free ids and default fields", () => {
  let graph = blankScript("New");
  const first = addNode(graph, "click", { x: 1, y: 2 });
  graph = first.graph;
  const second = addNode(graph, "click", { x: 3, y: 4 });
  assert.equal(first.id, "click_1");
  assert.equal(second.id, "click_2");
  assert.deepEqual(defaultKind("loop"), {
    type: "loop",
    over: { mode: "count", times: 3 },
  });
  for (const type of PALETTE) assert.equal(defaultKind(type).type, type);
});

test("a handle leads to one node", () => {
  let graph = blankScript("New");
  graph = addNode(graph, "navigate", { x: 0, y: 0 }).graph;
  graph = addNode(graph, "click", { x: 0, y: 0 }).graph;
  graph = connect(graph, "start", "next", "navigate_1");
  graph = connect(graph, "start", "next", "click_1");
  graph = connect(graph, "navigate_1", "error", "click_1");
  assert.equal(graph.edges.length, 2);
  assert.equal(graph.edges.find((e) => e.source === "start").target, "click_1");
  assert.equal(
    graph.edges.find((e) => e.source === "start").source_handle,
    undefined,
  );
  assert.equal(
    graph.edges.find((e) => e.source === "navigate_1").source_handle,
    "error",
  );
  assert.equal(connect(graph, "click_1", "next", "click_1"), graph);
});

test("removing a node removes its edges", () => {
  let graph = blankScript("New");
  graph = addNode(graph, "click", { x: 0, y: 0 }).graph;
  graph = connect(graph, "start", "next", "click_1");
  const removed = removeElements(graph, ["click_1"]);
  assert.equal(removed.nodes.length, 1);
  assert.equal(removed.edges.length, 0);
});

test("tokens come from inputs, stored values and loops", () => {
  const graph = {
    ...blankScript("New"),
    inputs: [
      { key: "email", kind: "var" },
      { key: "password", kind: "secret" },
      { key: "city", kind: "row" },
    ],
  };
  graph.nodes.push(
    node("x", "extract", 0, 0, { into: "price", source: "text" }),
  );
  graph.nodes.push(
    node("l", "loop", 0, 0, { over: { mode: "count", times: 2 } }),
  );
  const tokens = tokenSuggestions(graph);
  for (const token of [
    "{{vars.email}}",
    "{{secrets.password}}",
    "{{row.city}}",
    "{{vars.price}}",
    "{{profile.name}}",
    "{{loop.index}}",
  ]) {
    assert.ok(tokens.includes(token), token);
  }
});

test("a run marks the nodes it ran and the edges it followed", () => {
  const marks = traceMarks({
    script_id: "x",
    status: "failed",
    duration_ms: 10,
    steps: [
      {
        node_id: "start",
        kind: "start",
        status: "ok",
        duration_ms: 0,
        followed: "next",
      },
      {
        node_id: "c",
        kind: "click",
        status: "ok",
        duration_ms: 3,
        followed: "next",
        iteration: 0,
      },
      { node_id: "c", kind: "click", status: "failed", duration_ms: 3 },
    ],
  });
  assert.equal(marks.nodes.get("start"), "ok");
  assert.equal(marks.nodes.get("c"), "failed");
  assert.ok(marks.followed.has("start|next"));
  assert.equal(traceMarks(null).nodes.size, 0);
});

test("a stored script opens with each node's kind under kind", () => {
  const stored = {
    ...blankScript("s"),
    nodes: [
      { id: "start", type: "start", position: { x: 0, y: 0 } },
      {
        id: "go",
        type: "navigate",
        url: "https://example.com",
        wait_until: "load",
        disabled: true,
        position: { x: 0, y: 120 },
      },
      { id: "loop", type: "loop", over: { mode: "count", count: 2 } },
    ],
  };
  const graph = fromStored(stored);
  assert.deepEqual(graph.nodes[1], {
    id: "go",
    disabled: true,
    position: { x: 0, y: 120 },
    kind: { type: "navigate", url: "https://example.com", wait_until: "load" },
  });
  assert.ok(tokenSuggestions(graph).includes("{{loop.index}}"));
  assert.deepEqual(toStored(graph).nodes, stored.nodes);
});

test("a node already in the editor's shape is kept", () => {
  const graph = blankScript("s");
  assert.deepEqual(fromStored(graph).nodes, graph.nodes);
  assert.deepEqual(toStored(graph).nodes, [
    { id: "start", type: "start", position: { x: 0, y: 0 } },
  ]);
});
