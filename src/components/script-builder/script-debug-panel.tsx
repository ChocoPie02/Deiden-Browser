import { invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { LuPlay, LuStepForward, LuTrash2 } from "react-icons/lu";
import { LoadingButton } from "@/components/loading-button";
import { Button } from "@/components/ui/button";
import { FOCUS_RING } from "@/components/ui/focus-ring";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { translateBackendError } from "@/lib/backend-errors";
import type { RunTrace, ScriptGraph } from "@/lib/script-graph";
import { showErrorToast, showSuccessToast } from "@/lib/toast-utils";
import { cn } from "@/lib/utils";
import type { BrowserProfile } from "@/types";

interface SecretInfo {
  name: string;
  updated_at: number;
}

/**
 * The secrets a script asks for, set on one profile. Values are write-only:
 * the device seals them and only their names come back.
 */
function ProfileSecrets({
  profileId,
  names,
}: {
  profileId: string;
  names: string[];
}) {
  const { t } = useTranslation();
  const [stored, setStored] = useState<Set<string>>(new Set());
  const [values, setValues] = useState<Record<string, string>>({});

  const load = useCallback(async () => {
    try {
      const list = await invoke<SecretInfo[]>("list_profile_secrets", {
        profileId,
      });
      setStored(new Set(list.map((secret) => secret.name)));
    } catch (err) {
      showErrorToast(translateBackendError(t, err));
    }
  }, [profileId, t]);

  useEffect(() => {
    setValues({});
    void load();
  }, [load]);

  if (names.length === 0) return null;
  return (
    <div data-slot="script-secrets" className="flex flex-col gap-2">
      <span className="text-sm font-medium">{t("scripts.debug.secrets")}</span>
      {names.map((name) => (
        <div key={name} className="flex items-center gap-1">
          <Input
            type="password"
            autoComplete="off"
            aria-label={name}
            placeholder={
              stored.has(name)
                ? t("scripts.debug.secretStored", { name })
                : t("scripts.debug.secretMissing", { name })
            }
            value={values[name] ?? ""}
            onChange={(event) => {
              setValues((current) => ({
                ...current,
                [name]: event.target.value,
              }));
            }}
            className="flex-1"
          />
          <Button
            size="sm"
            variant="soft"
            disabled={!values[name]}
            onClick={async () => {
              try {
                await invoke("set_profile_secret", {
                  profileId,
                  name,
                  value: values[name],
                });
                setValues((current) => ({ ...current, [name]: "" }));
                showSuccessToast(t("scripts.debug.secretSaved", { name }));
                await load();
              } catch (err) {
                showErrorToast(translateBackendError(t, err));
              }
            }}
          >
            {t("common.buttons.save")}
          </Button>
          {stored.has(name) && (
            <Button
              size="icon"
              variant="subtle"
              aria-label={t("scripts.debug.secretDelete", { name })}
              onClick={async () => {
                try {
                  await invoke("delete_profile_secret", { profileId, name });
                  await load();
                } catch (err) {
                  showErrorToast(translateBackendError(t, err));
                }
              }}
            >
              <LuTrash2 className="size-4" />
            </Button>
          )}
        </div>
      ))}
    </div>
  );
}

export function ScriptDebugPanel({
  graph,
  profiles,
  runningProfiles,
  breakpointId,
  trace,
  onTrace,
  beforeRun,
  onSelectNode,
}: {
  graph: ScriptGraph;
  profiles: BrowserProfile[];
  runningProfiles: Set<string>;
  /** The node a "run to here" stops before. */
  breakpointId: string | null;
  trace: RunTrace | null;
  onTrace: (trace: RunTrace | null) => void;
  /** Writes the editor's pending edit, so the run sees what is drawn. */
  beforeRun: () => Promise<void>;
  onSelectNode: (id: string) => void;
}) {
  const { t } = useTranslation();
  const [profileId, setProfileId] = useState<string | null>(null);
  const [vars, setVars] = useState<Record<string, string>>({});
  const [running, setRunning] = useState(false);

  useEffect(() => {
    if (profileId && profiles.some((profile) => profile.id === profileId)) {
      return;
    }
    const open = profiles.find((profile) => runningProfiles.has(profile.id));
    setProfileId(open?.id ?? profiles[0]?.id ?? null);
  }, [profiles, runningProfiles, profileId]);

  const varInputs = graph.inputs.filter(
    (input) => input.kind === "var" && input.key,
  );
  const secretNames = graph.inputs
    .filter((input) => input.kind === "secret" && input.key)
    .map((input) => input.key);
  const isOpen = profileId !== null && runningProfiles.has(profileId);

  const run = async (breakpoint: string | null) => {
    if (!profileId) return;
    setRunning(true);
    onTrace(null);
    try {
      await beforeRun();
      const result = await invoke<RunTrace>("debug_run_script", {
        scriptId: graph.id,
        profileId,
        vars,
        breakpointNodeId: breakpoint,
        stepLimit: null,
      });
      onTrace(result);
    } catch (err) {
      showErrorToast(translateBackendError(t, err));
    } finally {
      setRunning(false);
    }
  };

  const label = (id: string) => {
    const node = graph.nodes.find((candidate) => candidate.id === id);
    return node?.label || id;
  };

  return (
    <div data-slot="script-debug" className="flex flex-col gap-3">
      <div className="flex flex-col gap-1">
        <Label>{t("scripts.debug.profile")}</Label>
        <Select
          value={profileId ?? ""}
          onValueChange={(id) => {
            setProfileId(id);
          }}
        >
          <SelectTrigger
            data-slot="script-debug-profile"
            aria-label={t("scripts.debug.profile")}
          >
            <SelectValue placeholder={t("scripts.debug.noProfile")} />
          </SelectTrigger>
          <SelectContent>
            {profiles.map((profile) => (
              <SelectItem key={profile.id} value={profile.id}>
                {runningProfiles.has(profile.id)
                  ? t("scripts.debug.profileOpen", { name: profile.name })
                  : profile.name}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
        {profileId && !isOpen && (
          <span className="text-xs text-muted-foreground">
            {t("scripts.debug.launchFirst")}
          </span>
        )}
      </div>

      {varInputs.map((input) => (
        <div key={input.key} className="flex flex-col gap-1">
          <Label htmlFor={`script-var-${input.key}`}>
            {t("scripts.debug.var", { name: input.key })}
          </Label>
          <Input
            id={`script-var-${input.key}`}
            value={vars[input.key] ?? ""}
            onChange={(event) => {
              setVars((current) => ({
                ...current,
                [input.key]: event.target.value,
              }));
            }}
          />
        </div>
      ))}

      {profileId && (
        <ProfileSecrets profileId={profileId} names={secretNames} />
      )}

      <div className="flex flex-wrap gap-2">
        <LoadingButton
          data-slot="script-run"
          size="sm"
          isLoading={running}
          disabled={!isOpen || !graph.id}
          onClick={() => {
            void run(null);
          }}
        >
          <LuPlay className="size-4" />
          {t("scripts.debug.run")}
        </LoadingButton>
        <Button
          size="sm"
          variant="soft"
          disabled={!isOpen || running || !breakpointId}
          onClick={() => {
            void run(breakpointId);
          }}
        >
          <LuStepForward className="size-4" />
          {t("scripts.debug.runToNode")}
        </Button>
      </div>

      {trace && (
        <div data-slot="script-trace" className="flex flex-col gap-1">
          <span className="text-sm font-medium">
            {t(`scripts.debug.status.${trace.status}`)}
            <span className="ml-2 text-xs text-muted-foreground">
              {t("scripts.debug.duration", { ms: trace.duration_ms })}
            </span>
          </span>
          <ol className="flex flex-col gap-0.5">
            {trace.steps.map((step, index) => (
              <li key={`${step.node_id}-${index}`}>
                <button
                  type="button"
                  onClick={() => {
                    onSelectNode(step.node_id);
                  }}
                  className={cn(
                    "w-full rounded px-1.5 py-1 text-left text-xs hover:bg-foreground/5",
                    step.status === "failed" && "text-destructive",
                    step.status === "skipped" && "text-muted-foreground",
                    FOCUS_RING,
                  )}
                >
                  <span>{label(step.node_id)}</span>
                  <span className="ml-1 text-muted-foreground">
                    {t(`scripts.nodes.${step.kind}`)}
                    {step.iteration !== undefined && ` #${step.iteration + 1}`}
                    {` · ${step.duration_ms} ms`}
                  </span>
                  {step.error && (
                    <span className="block font-mono text-[11px]">
                      {step.error.code}: {step.error.message}
                    </span>
                  )}
                </button>
              </li>
            ))}
          </ol>
          {trace.error && !trace.steps.some((step) => step.error) && (
            <span className="font-mono text-[11px] text-destructive">
              {trace.error.code}: {trace.error.message}
            </span>
          )}
        </div>
      )}
    </div>
  );
}
