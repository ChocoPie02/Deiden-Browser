import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { LuPlus, LuX } from "react-icons/lu";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Textarea } from "@/components/ui/textarea";
import type {
  ScriptGraph,
  ScriptInputParam,
  ScriptNode,
  ScriptNodeKind,
} from "@/lib/script-graph";

const INPUT_KINDS = ["var", "secret", "row"] as const;

function kindFields(kind: ScriptNodeKind): string {
  const { type: _type, ...fields } = kind;
  return JSON.stringify(fields, null, 2);
}

/** Token chips; a click puts the token at the caret of the fields editor. */
function TokenChips({
  tokens,
  onInsert,
}: {
  tokens: string[];
  onInsert: (token: string) => void;
}) {
  const { t } = useTranslation();
  if (tokens.length === 0) return null;
  return (
    <div className="flex flex-col gap-1">
      <span className="text-xs text-muted-foreground">
        {t("scripts.inspector.tokens")}
      </span>
      <div data-slot="script-tokens" className="flex flex-wrap gap-1">
        {tokens.map((token) => (
          <button
            key={token}
            type="button"
            onMouseDown={(event) => {
              // Keep the caret in the editor.
              event.preventDefault();
            }}
            onClick={() => {
              onInsert(token);
            }}
            className="cursor-pointer rounded bg-foreground/5 px-1.5 py-0.5 font-mono text-[11px] hover:bg-foreground/10"
          >
            {token}
          </button>
        ))}
      </div>
    </div>
  );
}

export function NodeInspector({
  node,
  tokens,
  onChange,
}: {
  node: ScriptNode;
  tokens: string[];
  onChange: (patch: Partial<Omit<ScriptNode, "id">>) => void;
}) {
  const { t } = useTranslation();
  const [draft, setDraft] = useState(() => kindFields(node.kind));
  const [parseError, setParseError] = useState(false);
  const editor = useRef<HTMLTextAreaElement>(null);

  // A different node, or the node changed from outside the editor.
  useEffect(() => {
    if (document.activeElement === editor.current) return;
    setDraft(kindFields(node.kind));
    setParseError(false);
  }, [node.kind]);

  const applyDraft = (text: string) => {
    setDraft(text);
    try {
      const fields = JSON.parse(text);
      if (!fields || typeof fields !== "object" || Array.isArray(fields)) {
        throw new Error("not an object");
      }
      setParseError(false);
      onChange({ kind: { ...fields, type: node.kind.type } });
    } catch {
      setParseError(true);
    }
  };

  const insertToken = (token: string) => {
    const area = editor.current;
    const start = area?.selectionStart ?? draft.length;
    const end = area?.selectionEnd ?? draft.length;
    applyDraft(draft.slice(0, start) + token + draft.slice(end));
    requestAnimationFrame(() => {
      area?.focus();
      area?.setSelectionRange(start + token.length, start + token.length);
    });
  };

  return (
    <div data-slot="node-inspector" className="flex flex-col gap-3">
      <div className="text-sm font-medium">
        {t(`scripts.nodes.${node.kind.type}`)}
        <span className="ml-2 font-mono text-xs text-muted-foreground">
          {node.id}
        </span>
      </div>
      <div className="flex flex-col gap-1">
        <Label htmlFor="script-node-label">
          {t("scripts.inspector.label")}
        </Label>
        <Input
          id="script-node-label"
          value={node.label ?? ""}
          onChange={(event) => {
            onChange({ label: event.target.value || undefined });
          }}
        />
      </div>
      {node.kind.type !== "start" && (
        <>
          <div className="flex flex-col gap-1">
            <Label htmlFor="script-node-fields">
              {t("scripts.inspector.fields")}
            </Label>
            <Textarea
              id="script-node-fields"
              ref={editor}
              value={draft}
              spellCheck={false}
              rows={8}
              aria-invalid={parseError}
              className="font-mono text-xs"
              onChange={(event) => {
                applyDraft(event.target.value);
              }}
              onBlur={() => {
                if (!parseError) setDraft(kindFields(node.kind));
              }}
            />
            {parseError && (
              <span role="alert" className="text-xs text-destructive">
                {t("scripts.inspector.invalidJson")}
              </span>
            )}
          </div>
          <TokenChips tokens={tokens} onInsert={insertToken} />
          <div className="flex flex-col gap-1">
            <Label htmlFor="script-node-timeout">
              {t("scripts.inspector.timeout")}
            </Label>
            <Input
              id="script-node-timeout"
              type="number"
              min={0}
              value={node.timeout_ms ?? ""}
              placeholder={t("scripts.inspector.timeoutDefault")}
              onChange={(event) => {
                const value = event.target.valueAsNumber;
                onChange({
                  timeout_ms: Number.isFinite(value) ? value : undefined,
                });
              }}
            />
          </div>
          <Label className="flex items-center gap-2 text-sm">
            <Checkbox
              checked={node.continue_on_error ?? false}
              onCheckedChange={(checked) => {
                onChange({ continue_on_error: checked === true });
              }}
            />
            {t("scripts.inspector.continueOnError")}
          </Label>
          <Label className="flex items-center gap-2 text-sm">
            <Checkbox
              checked={node.disabled ?? false}
              onCheckedChange={(checked) => {
                onChange({ disabled: checked === true });
              }}
            />
            {t("scripts.inspector.disabled")}
          </Label>
        </>
      )}
    </div>
  );
}

export function ScriptSettings({
  graph,
  onChange,
}: {
  graph: ScriptGraph;
  onChange: (patch: Partial<ScriptGraph>) => void;
}) {
  const { t } = useTranslation();
  const setInput = (index: number, patch: Partial<ScriptInputParam>) => {
    onChange({
      inputs: graph.inputs.map((input, i) =>
        i === index ? { ...input, ...patch } : input,
      ),
    });
  };
  return (
    <div data-slot="script-settings" className="flex flex-col gap-3">
      <div className="flex flex-col gap-1">
        <Label htmlFor="script-name">{t("scripts.inspector.name")}</Label>
        <Input
          id="script-name"
          value={graph.name}
          onChange={(event) => {
            onChange({ name: event.target.value });
          }}
        />
      </div>
      <div className="flex flex-col gap-1">
        <Label htmlFor="script-description">
          {t("scripts.inspector.description")}
        </Label>
        <Textarea
          id="script-description"
          rows={2}
          value={graph.description ?? ""}
          onChange={(event) => {
            onChange({ description: event.target.value || undefined });
          }}
        />
      </div>
      <div className="flex flex-col gap-2">
        <span className="text-sm font-medium">
          {t("scripts.inspector.inputs")}
        </span>
        {graph.inputs.map((input, index) => (
          <div key={index} className="flex items-center gap-1">
            <Input
              aria-label={t("scripts.inspector.inputKey")}
              value={input.key}
              className="flex-1 font-mono text-xs"
              onChange={(event) => {
                setInput(index, { key: event.target.value });
              }}
            />
            <Select
              value={input.kind}
              onValueChange={(kind) => {
                setInput(index, { kind });
              }}
            >
              <SelectTrigger
                className="w-28"
                aria-label={t("scripts.inspector.inputKind")}
              >
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {INPUT_KINDS.map((kind) => (
                  <SelectItem key={kind} value={kind}>
                    {t(`scripts.inputKinds.${kind}`)}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
            <Button
              variant="subtle"
              size="icon"
              aria-label={t("scripts.inspector.removeInput")}
              onClick={() => {
                onChange({
                  inputs: graph.inputs.filter((_, i) => i !== index),
                });
              }}
            >
              <LuX className="size-4" />
            </Button>
          </div>
        ))}
        <Button
          variant="soft"
          size="sm"
          className="self-start"
          onClick={() => {
            onChange({
              inputs: [
                ...graph.inputs,
                { key: "", kind: "var", required: true },
              ],
            });
          }}
        >
          <LuPlus className="size-4" />
          {t("scripts.inspector.addInput")}
        </Button>
      </div>
      <p className="text-xs text-muted-foreground">
        {t("scripts.inspector.hint")}
      </p>
    </div>
  );
}
