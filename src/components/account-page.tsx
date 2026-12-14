import { invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { LuEye, LuEyeOff, LuLogOut, LuServer, LuUser } from "react-icons/lu";
import { LoadingButton } from "@/components/loading-button";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent } from "@/components/ui/dialog";
import { SoftFields } from "@/components/ui/field-variant";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  FeatureIcon,
  SettingsPanel,
  StatusLight,
} from "@/components/ui/settings-panel";
import { useCloudAuth } from "@/hooks/use-cloud-auth";
import { translateBackendError } from "@/lib/backend-errors";
import { showErrorToast, showSuccessToast } from "@/lib/toast-utils";
import { cn } from "@/lib/utils";
import type { SyncServerCheck, SyncSettings } from "@/types";

interface AccountPageProps {
  isOpen: boolean;
  onClose: () => void;
  subPage?: boolean;
}

type ConnectionStatus =
  | "unknown"
  | "testing"
  | "connected"
  | "error"
  | "token-rejected";

export function AccountPage({ isOpen, onClose, subPage }: AccountPageProps) {
  const { t } = useTranslation();
  // Deiden syncs with the person's own server only. A device still signed in
  // to a cloud account from an earlier build is asked to sign out first: the
  // backend refuses a shared token while an account session exists.
  const {
    user,
    isLoggedIn,
    isLoading: isCloudLoading,
    logout,
  } = useCloudAuth();
  const [isLoggingOut, setIsLoggingOut] = useState(false);

  // Self-hosted server state. Loaded once when the dialog opens and persisted
  // via `save_sync_settings` so the rest of the app picks up the new URL/token
  // from `SettingsManager`.
  const [serverUrl, setServerUrl] = useState("");
  const [token, setToken] = useState("");
  const [showToken, setShowToken] = useState(false);
  const [isSavingSelfHosted, setIsSavingSelfHosted] = useState(false);
  const [isTestingConnection, setIsTestingConnection] = useState(false);
  const [connectionStatus, setConnectionStatus] =
    useState<ConnectionStatus>("unknown");

  const hasConfig = Boolean(serverUrl && token);
  const selfHostedDisabled = isCloudLoading;

  const handleLogout = async () => {
    setIsLoggingOut(true);
    try {
      await logout();
      // The backend wipes sync URL + token as part of cloud_logout (see
      // `cloud_auth::cloud_logout`); pull the now-empty settings back into
      // the form so the server fields don't show the pre-logout URL.
      await loadSelfHostedSettings();
      showSuccessToast(t("account.loggedOut"));
    } catch (e) {
      showErrorToast(translateBackendError(t, e));
    } finally {
      setIsLoggingOut(false);
    }
  };

  const loadSelfHostedSettings = useCallback(async () => {
    try {
      const settings = await invoke<SyncSettings>("get_sync_settings");
      setServerUrl(settings.sync_server_url ?? "");
      setToken(settings.sync_token ?? "");
      setConnectionStatus(
        settings.sync_server_url && settings.sync_token ? "unknown" : "unknown",
      );
    } catch (error) {
      console.error("Failed to load sync settings:", error);
    }
  }, []);

  useEffect(() => {
    if (isOpen) {
      void loadSelfHostedSettings();
    }
  }, [isOpen, loadSelfHostedSettings]);

  // The backend asks the server, its storage host and, with the token, an
  // authenticated route: the same client that syncs, so "connected" means
  // sync can actually run.
  const checkServer = useCallback(async () => {
    const result = await invoke<SyncServerCheck>(
      "check_sync_server_connection",
      { serverUrl, token: token || null },
    );
    const outcome =
      !result.server_reachable || result.storage_ready === false
        ? ("error" as const)
        : result.storage_reachable === false
          ? ("storage-unreachable" as const)
          : result.token_accepted === false
            ? ("token-rejected" as const)
            : ("connected" as const);
    setConnectionStatus(outcome === "storage-unreachable" ? "error" : outcome);
    return { outcome, endpoint: result.storage_endpoint ?? "" };
  }, [serverUrl, token]);

  const outcomeMessage = useCallback(
    (
      outcome: "error" | "storage-unreachable" | "token-rejected",
      endpoint: string,
    ) =>
      outcome === "token-rejected"
        ? t("sync.config.tokenRejected")
        : outcome === "storage-unreachable"
          ? t("sync.config.storageUnreachable", { endpoint })
          : t("sync.config.serverError"),
    [t],
  );

  const handleTestConnection = useCallback(async () => {
    if (!serverUrl) {
      showErrorToast(t("sync.config.serverUrlRequired"));
      return;
    }
    setIsTestingConnection(true);
    setConnectionStatus("testing");
    try {
      const { outcome, endpoint } = await checkServer();
      if (outcome === "connected") {
        showSuccessToast(t("sync.config.connectionSuccess"));
      } else {
        showErrorToast(outcomeMessage(outcome, endpoint));
      }
    } catch {
      setConnectionStatus("error");
      showErrorToast(t("sync.config.connectFailed"));
    } finally {
      setIsTestingConnection(false);
    }
  }, [serverUrl, t, checkServer, outcomeMessage]);

  const handleSaveSelfHosted = useCallback(async () => {
    setIsSavingSelfHosted(true);
    try {
      // A token the server refuses would save fine and then fail every sync
      // in the background, so the server is asked before anything is stored.
      if (serverUrl && token) {
        const check = await checkServer().catch(() => null);
        if (check?.outcome === "token-rejected") {
          showErrorToast(outcomeMessage(check.outcome, check.endpoint));
          return;
        }
      }
      await invoke<SyncSettings>("save_sync_settings", {
        syncServerUrl: serverUrl || null,
        syncToken: token || null,
      });
      try {
        await invoke("restart_sync_service");
      } catch (e) {
        console.error("Failed to restart sync service:", e);
      }
      showSuccessToast(t("sync.config.settingsSaved"));
    } catch (error) {
      console.error("Failed to save sync settings:", error);
      // Use the structured backend-error translator so the cloud-vs-self-
      // hosted mutex (`SELF_HOSTED_REQUIRES_LOGOUT`) shows a clear message
      // instead of the generic "save failed" toast.
      showErrorToast(translateBackendError(t, error));
    } finally {
      setIsSavingSelfHosted(false);
    }
  }, [serverUrl, token, t, checkServer, outcomeMessage]);

  const handleDisconnectSelfHosted = useCallback(async () => {
    setIsSavingSelfHosted(true);
    try {
      await invoke<SyncSettings>("save_sync_settings", {
        syncServerUrl: null,
        syncToken: null,
      });
      try {
        await invoke("restart_sync_service");
      } catch (e) {
        console.error("Failed to restart sync service:", e);
      }
      setServerUrl("");
      setToken("");
      setConnectionStatus("unknown");
      showSuccessToast(t("sync.config.disconnected"));
    } catch (error) {
      console.error("Failed to disconnect:", error);
      showErrorToast(t("sync.config.disconnectFailed"), {
        description: translateBackendError(t, error),
      });
    } finally {
      setIsSavingSelfHosted(false);
    }
  }, [t]);

  const connectionTone = {
    unknown: "muted",
    testing: "muted",
    connected: "success",
    error: "destructive",
    "token-rejected": "destructive",
  } as const;
  const connectionLabel = {
    unknown: t("account.selfHosted.statusUnknown"),
    testing: t("appFeedback.checking"),
    connected: t("sync.status.connected"),
    error: t("sync.status.error"),
    "token-rejected": t("sync.status.tokenRejected"),
  };

  return (
    <Dialog open={isOpen} onOpenChange={onClose} subPage={subPage}>
      <DialogContent className="flex max-h-[calc(100vh-5rem)] max-w-3xl flex-col">
        <div className="min-h-0 flex-1 overflow-y-auto">
          <div
            data-testid="server-page"
            className={cn(
              "@container flex flex-col gap-3",
              subPage && "mx-auto w-full max-w-4xl",
            )}
          >
            {isLoggedIn && user && (
              <SettingsPanel
                data-testid="server-legacy-account"
                className="flex flex-wrap items-center gap-3"
              >
                <FeatureIcon active={false}>
                  <LuUser />
                </FeatureIcon>
                <div className="min-w-0 flex-1">
                  <p className="text-sm font-medium">
                    {t("account.legacyCloud.title")}
                  </p>
                  <p className="mt-0.5 text-xs leading-relaxed text-muted-foreground">
                    {t("account.legacyCloud.body", { email: user.email })}
                  </p>
                </div>
                <LoadingButton
                  size="sm"
                  variant="soft"
                  isLoading={isLoggingOut}
                  onClick={() => {
                    void handleLogout();
                  }}
                  className="h-8 gap-1.5 rounded-lg text-xs text-destructive-text hover:bg-destructive/10"
                >
                  <LuLogOut className="size-3.5" />
                  {t("account.logout")}
                </LoadingButton>
              </SettingsPanel>
            )}
            {isLoggedIn || selfHostedDisabled ? null : (
              <SettingsPanel className="flex flex-col gap-4">
                <div className="flex items-start gap-3">
                  <FeatureIcon active={connectionStatus === "connected"}>
                    <LuServer />
                  </FeatureIcon>
                  <div className="min-w-0 flex-1">
                    <p className="text-sm font-medium">
                      {t("account.selfHosted.title")}
                    </p>
                    <p className="mt-0.5 text-xs leading-relaxed text-muted-foreground">
                      {t("account.selfHosted.description")}
                    </p>
                    <p className="mt-1 text-xs leading-relaxed text-muted-foreground">
                      {t("account.selfHosted.setupHint")}
                    </p>
                  </div>
                </div>

                <SoftFields>
                  <div className="grid gap-4 @xl:grid-cols-2">
                    <div className="space-y-1.5">
                      <Label
                        htmlFor="self-hosted-server-url"
                        className={FIELD_LABEL_CLASS}
                      >
                        {t("sync.serverUrl")}
                      </Label>
                      <Input
                        id="self-hosted-server-url"
                        type="url"
                        placeholder={t("sync.serverUrlPlaceholder")}
                        value={serverUrl}
                        onChange={(e) => {
                          setServerUrl(e.target.value);
                          setConnectionStatus("unknown");
                        }}
                        autoComplete="off"
                        spellCheck={false}
                      />
                    </div>

                    <div className="space-y-1.5">
                      <Label
                        htmlFor="self-hosted-token"
                        className={FIELD_LABEL_CLASS}
                      >
                        {t("sync.token")}
                      </Label>
                      <div className="relative">
                        <Input
                          id="self-hosted-token"
                          type={showToken ? "text" : "password"}
                          placeholder={t("sync.tokenPlaceholder")}
                          value={token}
                          onChange={(e) => {
                            setToken(e.target.value);
                            setConnectionStatus("unknown");
                          }}
                          autoComplete="off"
                          spellCheck={false}
                          className="pr-10"
                        />
                        <Button
                          type="button"
                          variant="subtle"
                          size="icon"
                          onClick={() => {
                            setShowToken((v) => !v);
                          }}
                          aria-label={
                            showToken
                              ? t("common.aria.hideToken")
                              : t("common.aria.showToken")
                          }
                          className="absolute top-1/2 right-1.5 size-6 -translate-y-1/2 rounded-md"
                        >
                          {showToken ? (
                            <LuEyeOff className="size-3.5" />
                          ) : (
                            <LuEye className="size-3.5" />
                          )}
                        </Button>
                      </div>
                    </div>
                  </div>
                </SoftFields>

                <div className="flex flex-wrap items-center gap-2">
                  <span
                    role="status"
                    className="mr-auto inline-flex items-center gap-2 text-xs text-muted-foreground"
                  >
                    <StatusLight
                      tone={connectionTone[connectionStatus]}
                      live={
                        connectionStatus === "testing" ||
                        connectionStatus === "connected"
                      }
                    />
                    <span>{t("account.selfHosted.connectionStatus")}</span>
                    <span className="font-medium text-foreground">
                      {connectionLabel[connectionStatus]}
                    </span>
                  </span>
                  {hasConfig && (
                    <Button
                      size="sm"
                      variant="subtle"
                      disabled={isSavingSelfHosted || isTestingConnection}
                      onClick={() => void handleDisconnectSelfHosted()}
                      className="h-8 rounded-lg text-xs hover:bg-destructive/10 hover:text-destructive-text"
                    >
                      {t("account.selfHosted.disconnect")}
                    </Button>
                  )}
                  <LoadingButton
                    size="sm"
                    variant="soft"
                    isLoading={isTestingConnection}
                    disabled={!serverUrl || isSavingSelfHosted}
                    onClick={() => void handleTestConnection()}
                    className="h-8 rounded-lg text-xs"
                  >
                    {t("account.selfHosted.testConnection")}
                  </LoadingButton>
                  <LoadingButton
                    size="sm"
                    isLoading={isSavingSelfHosted}
                    disabled={!serverUrl || !token || isTestingConnection}
                    onClick={() => void handleSaveSelfHosted()}
                    className="h-8 rounded-lg text-xs"
                  >
                    {t("common.buttons.save")}
                  </LoadingButton>
                </div>
              </SettingsPanel>
            )}
          </div>
        </div>
      </DialogContent>
    </Dialog>
  );
}

const FIELD_LABEL_CLASS = "text-xs font-medium text-muted-foreground";
