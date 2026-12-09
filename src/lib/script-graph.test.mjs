import assert from "node:assert/strict";
import test from "node:test";
import {
  issueTargets,
  layoutPositions,
  nodeDetail,
  outputHandles,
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
