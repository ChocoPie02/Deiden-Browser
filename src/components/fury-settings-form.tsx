import { invoke } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import { ProBadge } from "@/components/ui/pro-badge";
import { RippleButton } from "@/components/ui/ripple";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Textarea } from "@/components/ui/textarea";
import { useCloudAuth } from "@/hooks/use-cloud-auth";
import { getEntitlements } from "@/lib/entitlements";
import type { FuryCatalog } from "@/lib/fury-personas";
import type { BrowserProfile, LaunchOptions } from "@/types";

/** What the form edits: the persona, a new seed, and the launch switches. */
export interface FurySettingsDraft {
  furyPersona: string;
  newSeed: boolean;
  launchOptions: LaunchOptions;
  launchArgs: string[];
}

export function furySettingsOf(profile: BrowserProfile): FurySettingsDraft {
  return {
    furyPersona: profile.fury_config?.persona.id ?? "",
    newSeed: false,
    launchOptions: profile.launch_options ?? {},
    launchArgs: profile.launch_args ?? [],
  };
}

const tidyArgs = (args: string[]) =>
  args.map((arg) => arg.trim()).filter(Boolean);

/** Saves what changed. The launch arguments go last: they alone need a plan. */
export async function saveFurySettings(
  profile: BrowserProfile,
  draft: FurySettingsDraft,
): Promise<void> {
  const stored = furySettingsOf(profile);
  const options = draft.launchOptions;
  const patch: Record<string, unknown> = {};
  if (draft.furyPersona && draft.furyPersona !== stored.furyPersona) {
    patch.fury_persona = draft.furyPersona;
  }
  if (draft.newSeed) patch.new_device = true;
  for (const key of [
    "randomize_fingerprint_on_launch",
    "block_images",
    "block_webgl",
    "restore_session",
    "persona_screen",
  ] as const) {
    if (
      options[key] !== undefined &&
      options[key] !== stored.launchOptions[key]
    ) {
      patch[key] = options[key];
    }
  }
  if (Object.keys(patch).length > 0) {
    await invoke("bulk_update_profiles", {
      profileIds: [profile.id],
      patch,
    });
  }
  const args = tidyArgs(draft.launchArgs);
  if (JSON.stringify(args) !== JSON.stringify(tidyArgs(stored.launchArgs))) {
    await invoke("update_profile_launch_args", {
      profileId: profile.id,
      launchArgs: args,
    });
  }
}

/** A labelled checkbox with an optional line under it. */
export function OptionCheckbox({
  id,
  checked,
  onChange,
  disabled,
  label,
  description,
}: {
  id: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
  disabled: boolean;
  label: string;
  description?: string;
}) {
  return (
    <div className="space-y-1">
      <div className="flex items-center gap-x-2">
        <Checkbox
          id={id}
          checked={checked}
          onCheckedChange={(value) => onChange(value === true)}
          disabled={disabled}
        />
        <Label htmlFor={id} className="font-medium">
          {label}
        </Label>
      </div>
      {description && (
        <p className="ml-6 text-xs text-muted-foreground">{description}</p>
      )}
    </div>
  );
}

/** One launch argument per line; refused without browser automation. */
export function LaunchArgumentsEditor({
  value,
  onChange,
  readOnly,
}: {
  value: string[];
  onChange: (value: string[]) => void;
  readOnly: boolean;
}) {
  const { t } = useTranslation();
  const { user } = useCloudAuth();
  const unlocked = getEntitlements(user).browserAutomation;
  return (
    <div className="space-y-3">
      <div className="flex items-center justify-between gap-2">
        <Label
          htmlFor="profile-launch-args"
          className="flex items-center gap-2"
        >
          {t("fingerprint.launchArgs")}
          {!unlocked && <ProBadge />}
        </Label>
        {value.some((arg) => arg.trim()) && (
          <RippleButton
            variant="ghost"
            size="sm"
            disabled={readOnly}
            onClick={() => onChange([])}
          >
            {t("common.buttons.clear")}
          </RippleButton>
        )}
      </div>
      <Textarea
        id="profile-launch-args"
        aria-describedby="profile-launch-args-description"
        value={value.join("\n")}
        onChange={(event) => onChange(event.target.value.split("\n"))}
        disabled={readOnly || !unlocked}
        placeholder={t("common.placeholders.example", {
          value: "--disable-gpu",
        })}
        className="min-h-24 font-mono text-sm"
        spellCheck={false}
      />
      <p
        id="profile-launch-args-description"
        className="text-sm text-muted-foreground"
      >
        {t("fingerprint.launchArgsDescription")}
      </p>
    </div>
  );
}

/** The built-in Fury personas, as a select. Empty until the catalog loads. */
export function FuryPersonaSelect({
  id,
  value,
  onChange,
  disabled,
}: {
  id: string;
  value: string;
  onChange: (value: string) => void;
  disabled: boolean;
}) {
  const { t } = useTranslation();
  const [catalog, setCatalog] = useState<FuryCatalog | null>(null);

  useEffect(() => {
    let live = true;
    invoke<FuryCatalog>("list_fury_personas")
      .then((answer) => {
        if (live) setCatalog(answer);
      })
      .catch((error: unknown) => {
        console.error("Failed to load Fury personas:", error);
      });
    return () => {
      live = false;
    };
  }, []);

  return (
    <Select
      value={value}
      onValueChange={onChange}
      disabled={disabled || !catalog}
    >
      <SelectTrigger id={id} variant="soft" className="w-full">
        <SelectValue />
      </SelectTrigger>
      <SelectContent>
        {(catalog?.personas ?? []).map((persona) => (
          <SelectItem key={persona.id} value={persona.id}>
            {t("createProfile.fury.personaLabel", {
              os: `${persona.os.name} ${persona.os.version}`,
              width: persona.screen.width,
              height: persona.screen.height,
            })}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  );
}

/**
 * A Fury profile's device and launch switches. The device is a built-in
 * persona with a seed of the profile's own; `editDevice` is false on plans
 * without fingerprint editing.
 */
export function FurySettingsForm({
  draft,
  onChange,
  readOnly,
  editDevice,
}: {
  draft: FurySettingsDraft;
  onChange: (draft: FurySettingsDraft) => void;
  readOnly: boolean;
  editDevice: boolean;
}) {
  const { t } = useTranslation();
  const setOption = (key: keyof LaunchOptions, value: boolean) =>
    onChange({
      ...draft,
      launchOptions: { ...draft.launchOptions, [key]: value },
    });
  const options = draft.launchOptions;
  const deviceLocked = readOnly || !editDevice;
  // A device new on every launch has no session to continue (fury/manager.rs).
  const randomized = options.randomize_fingerprint_on_launch === true;

  return (
    <div className="flex flex-col gap-4">
      <div className="space-y-1.5">
        <Label
          htmlFor="profile-fury-persona"
          className="flex items-center gap-2"
        >
          {t("createProfile.fury.persona")}
          {!editDevice && <ProBadge />}
        </Label>
        <FuryPersonaSelect
          id="profile-fury-persona"
          value={draft.furyPersona}
          onChange={(furyPersona) => onChange({ ...draft, furyPersona })}
          disabled={deviceLocked}
        />
        <p className="text-xs text-muted-foreground">
          {t("fingerprint.furyPersonaDescription")}
        </p>
      </div>

      <OptionCheckbox
        id="profile-new-seed"
        checked={draft.newSeed}
        onChange={(newSeed) => onChange({ ...draft, newSeed })}
        disabled={deviceLocked}
        label={t("fingerprint.newSeed")}
        description={t("fingerprint.newSeedDescription")}
      />
      <OptionCheckbox
        id="profile-randomize-seed"
        checked={options.randomize_fingerprint_on_launch === true}
        onChange={(value) =>
          setOption("randomize_fingerprint_on_launch", value)
        }
        disabled={deviceLocked}
        label={t("fingerprint.generateRandomOnLaunch")}
        description={t("fingerprint.generateRandomDescription")}
      />
      <OptionCheckbox
        id="profile-persona-screen"
        checked={options.persona_screen === true}
        onChange={(value) => setOption("persona_screen", value)}
        disabled={deviceLocked}
        label={t("fingerprint.personaScreen")}
        description={t("fingerprint.personaScreenDescription")}
      />
      <OptionCheckbox
        id="profile-restore-session"
        checked={options.restore_session !== false && !randomized}
        onChange={(value) => setOption("restore_session", value)}
        disabled={readOnly || randomized}
        label={t("fingerprint.restoreSession")}
        description={t("fingerprint.restoreSessionDescription")}
      />

      <div className="space-y-2">
        <p className="text-sm font-medium">
          {t("fingerprint.blockingOptions")}
        </p>
        <OptionCheckbox
          id="profile-block-images"
          checked={options.block_images === true}
          onChange={(value) => setOption("block_images", value)}
          disabled={readOnly}
          label={t("fingerprint.blockImages")}
        />
        <OptionCheckbox
          id="profile-block-webgl"
          checked={options.block_webgl === true}
          onChange={(value) => setOption("block_webgl", value)}
          disabled={readOnly}
          label={t("fingerprint.blockWebGL")}
        />
      </div>

      <LaunchArgumentsEditor
        value={draft.launchArgs}
        onChange={(launchArgs) => onChange({ ...draft, launchArgs })}
        readOnly={readOnly}
      />
    </div>
  );
}
