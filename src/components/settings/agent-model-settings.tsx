import { invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { SettingBlock } from "@/components/settings/settings-primitives";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { translateBackendError } from "@/lib/backend-errors";
import { showErrorToast, showSuccessToast } from "@/lib/toast-utils";

interface ModelSettings {
  provider: string;
  base_url: string;
  model: string;
  has_key: boolean;
  configured: boolean;
}

interface ModelCheck {
  latency_ms: number;
  input_tokens: number;
  output_tokens: number;
}

/** Endpoints people commonly use, to fill the address in one click. */
const PRESETS = [
  { id: "openai", url: "https://api.openai.com/v1" },
  { id: "openrouter", url: "https://openrouter.ai/api/v1" },
  { id: "ollama", url: "http://127.0.0.1:11434/v1" },
  { id: "lmstudio", url: "http://127.0.0.1:1234/v1" },
] as const;

/** The model the local agent engine calls: any OpenAI-compatible endpoint. */
export function AgentModelSettings() {
  const { t } = useTranslation();
  const ids = { url: useId(), model: useId(), key: useId() };
  const [saved, setSaved] = useState<ModelSettings | null>(null);
  const [baseUrl, setBaseUrl] = useState("");
  const [model, setModel] = useState("");
  const [apiKey, setApiKey] = useState("");
  const [busy, setBusy] = useState<"save" | "test" | null>(null);

  const load = useCallback(async () => {
    try {
      const settings = await invoke<ModelSettings>("get_agent_model_settings");
      setSaved(settings);
      setBaseUrl(settings.base_url);
      setModel(settings.model);
    } catch (error) {
      showErrorToast(translateBackendError(t, error));
    }
  }, [t]);

  useEffect(() => {
    void load();
  }, [load]);

  const dirty =
    !saved ||
    baseUrl.trim() !== saved.base_url ||
    model.trim() !== saved.model ||
    apiKey.length > 0;

  const save = async () => {
    setBusy("save");
    try {
      const settings = await invoke<ModelSettings>(
        "save_agent_model_settings",
        {
          baseUrl,
          model,
          apiKey: apiKey.length > 0 ? apiKey : null,
        },
      );
      setSaved(settings);
      setBaseUrl(settings.base_url);
      setModel(settings.model);
      setApiKey("");
      showSuccessToast(t("settings.agentModel.saved"));
    } catch (error) {
      showErrorToast(translateBackendError(t, error));
    } finally {
      setBusy(null);
    }
  };

  const clearKey = async () => {
    setBusy("save");
    try {
      const settings = await invoke<ModelSettings>(
        "save_agent_model_settings",
        { baseUrl, model, apiKey: "" },
      );
      setSaved(settings);
      setApiKey("");
    } catch (error) {
      showErrorToast(translateBackendError(t, error));
    } finally {
      setBusy(null);
    }
  };

  const test = async () => {
    setBusy("test");
    try {
      const check = await invoke<ModelCheck>("test_agent_model");
      showSuccessToast(
        t("settings.agentModel.testPassed", {
          ms: check.latency_ms,
          tokens: check.input_tokens + check.output_tokens,
        }),
      );
    } catch (error) {
      showErrorToast(translateBackendError(t, error));
    } finally {
      setBusy(null);
    }
  };

  return (
    <SettingBlock
      target="agent-model"
      label={t("settings.agentModel.label")}
      description={t("settings.agentModel.description")}
    >
      <div className="flex flex-wrap gap-1.5">
        {PRESETS.map((preset) => (
          <Button
            key={preset.id}
            variant="soft"
            size="sm"
            onClick={() => setBaseUrl(preset.url)}
          >
            {t(`settings.agentModel.presets.${preset.id}`)}
          </Button>
        ))}
      </div>
      <div className="grid gap-3 @md:grid-cols-2">
        <div className="flex flex-col gap-1.5">
          <Label htmlFor={ids.url} className="text-xs">
            {t("settings.agentModel.baseUrl")}
          </Label>
          <Input
            id={ids.url}
            variant="soft"
            value={baseUrl}
            placeholder="https://api.openai.com/v1"
            spellCheck={false}
            onChange={(event) => setBaseUrl(event.target.value)}
          />
        </div>
        <div className="flex flex-col gap-1.5">
          <Label htmlFor={ids.model} className="text-xs">
            {t("settings.agentModel.model")}
          </Label>
          <Input
            id={ids.model}
            variant="soft"
            value={model}
            placeholder={t("settings.agentModel.modelPlaceholder")}
            spellCheck={false}
            onChange={(event) => setModel(event.target.value)}
          />
        </div>
        <div className="flex flex-col gap-1.5 @md:col-span-2">
          <Label htmlFor={ids.key} className="text-xs">
            {t("settings.agentModel.apiKey")}
          </Label>
          <Input
            id={ids.key}
            variant="soft"
            type="password"
            autoComplete="off"
            value={apiKey}
            placeholder={
              saved?.has_key
                ? t("settings.agentModel.keySaved")
                : t("settings.agentModel.keyOptional")
            }
            onChange={(event) => setApiKey(event.target.value)}
          />
        </div>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <Button
          size="sm"
          disabled={!dirty || busy !== null || !baseUrl.trim() || !model.trim()}
          onClick={() => void save()}
        >
          {t("settings.agentModel.save")}
        </Button>
        <Button
          variant="soft"
          size="sm"
          disabled={!saved?.configured || dirty || busy !== null}
          onClick={() => void test()}
        >
          {busy === "test"
            ? t("settings.agentModel.testing")
            : t("settings.agentModel.test")}
        </Button>
        {saved?.has_key && (
          <Button
            variant="subtle"
            size="sm"
            disabled={busy !== null}
            onClick={() => void clearKey()}
          >
            {t("settings.agentModel.clearKey")}
          </Button>
        )}
      </div>
    </SettingBlock>
  );
}
