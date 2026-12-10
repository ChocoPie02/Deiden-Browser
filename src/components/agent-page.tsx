import { useCallback, useState } from "react";
import { useTranslation } from "react-i18next";
import { LuBot, LuCpu, LuPlug } from "react-icons/lu";
import {
  type AgentView,
  AgentWorkspace,
  type ChatSeed,
} from "@/components/agent-chat/workspace";
import { AgentShell } from "@/components/agent-shell";
import {
  ConnectedAgentsNav,
  ConnectedAgentsPane,
  type ConsoleTab,
  useConnectedAgents,
} from "@/components/connected-agents";
import { SetupGuide, useServerStep } from "@/components/self-host-guide";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog";
import { SoftFields } from "@/components/ui/field-variant";
import type { AgentConsole } from "@/hooks/use-agent-console";
import type { AgentAvailability } from "@/hooks/use-agent-tasks";
import {
  canUseScheduledAutomation,
  hasAgentIntegrations,
} from "@/lib/entitlements";
import type { BrowserProfile, CloudUser } from "@/types";

export type { AgentView };

interface AgentPageProps {
  isOpen: boolean;
  onClose: () => void;
  subPage?: boolean;
  /** The view asked for; null leaves the page on its default. */
  initialView: AgentView | null;
  /** Reports the person's own moves, so Mod+J toggles from where they are. */
  onViewChange?: (view: AgentView) => void;
  profiles: BrowserProfile[];
  cloudUser: CloudUser | null;
  agentConsole: AgentConsole;
  /** Opens Integrations on its remote tab. */
  onConnectAgent: () => void;
  onOpenAccount: () => void;
  /** Opens Settings on the AI agent section. */
  onOpenAgentSettings: () => void;
  /** Opens Integrations on its local API and MCP tab. */
  onOpenLocalMcp: () => void;
  agent: AgentAvailability;
  /**
   * Opens a new chat, from a profile's menu or the command palette, or a run
   * on the profiles table selection.
   */
  chatSeed: ChatSeed | null;
}

/**
 * The agent page. With the agent: chats first, and connected agents from the
 * sidebar. Without it: the console of agents connected over remote control.
 */
export function AgentPage({
  isOpen,
  onClose,
  subPage,
  initialView,
  onViewChange,
  profiles,
  cloudUser,
  agentConsole,
  onConnectAgent,
  onOpenAccount,
  onOpenAgentSettings,
  onOpenLocalMcp,
  agent,
  chatSeed,
}: AgentPageProps) {
  const { t } = useTranslation();
  const fallback: AgentView = agent.entitled ? "chat" : "conversation";
  const asked = initialView ?? fallback;
  const [view, setView] = useState<AgentView>(asked);
  const [adopted, setAdopted] = useState(asked);
  if (adopted !== asked) {
    setAdopted(asked);
    setView(asked);
  }
  // Only an account with the agent has chats to show.
  const shownView: AgentView =
    view === "chat" && !agent.entitled ? "conversation" : view;
  const changeView = useCallback(
    (next: AgentView) => {
      setView(next);
      onViewChange?.(next);
    },
    [onViewChange],
  );
  const consoleState = useConnectedAgents({
    enabled: isOpen && cloudUser !== null,
    cloudUser,
    agentConsole,
  });

  const needsSetup = !cloudUser && !agent.local;
  const serverStep = useServerStep(isOpen && needsSetup, onOpenAccount);

  const body = () => {
    if (needsSetup) {
      return (
        <SetupGuide
          testId="agent-setup-guide"
          icon={<LuBot />}
          title={t("agent.setup.guideTitle")}
          body={t("agent.setup.guideBody")}
          steps={[
            serverStep,
            {
              id: "agent",
              title: t("agent.setup.connectTitle"),
              body: t("agent.setup.connectBody"),
              actions: (
                <>
                  <Button
                    size="sm"
                    variant={serverStep.done ? "default" : "soft"}
                    data-testid="agent-setup-model"
                    className="h-8 gap-1.5 rounded-lg text-xs"
                    onClick={onOpenAgentSettings}
                  >
                    <LuCpu className="size-3.5" />
                    {t("agent.setup.modelAction")}
                  </Button>
                  <Button
                    size="sm"
                    variant="soft"
                    data-testid="agent-setup-mcp"
                    className="h-8 gap-1.5 rounded-lg text-xs"
                    onClick={onOpenLocalMcp}
                  >
                    <LuPlug className="size-3.5" />
                    {t("agent.setup.mcpAction")}
                  </Button>
                </>
              ),
            },
          ]}
        />
      );
    }
    if (agent.entitled) {
      return (
        <AgentWorkspace
          enabled={isOpen}
          view={shownView}
          onViewChange={changeView}
          profiles={profiles}
          agentConsole={agentConsole}
          consoleState={consoleState}
          canSchedule={canUseScheduledAutomation(cloudUser)}
          integrations={hasAgentIntegrations(cloudUser) && !agent.local}
          seed={chatSeed}
          onConnectAgent={onConnectAgent}
          onOpenAccount={onOpenAccount}
        />
      );
    }
    const tab = shownView as ConsoleTab;
    return (
      <AgentShell
        label={t("agent.console.title")}
        sidebar={
          <ConnectedAgentsNav
            tab={tab}
            onTab={changeView}
            state={consoleState}
            agentConsole={agentConsole}
            onConnectAgent={onConnectAgent}
          />
        }
      >
        <ConnectedAgentsPane
          tab={tab}
          onTab={changeView}
          state={consoleState}
          agentConsole={agentConsole}
          profiles={profiles}
          onConnectAgent={onConnectAgent}
          onOpenAccount={onOpenAccount}
        />
      </AgentShell>
    );
  };

  return (
    <Dialog open={isOpen} onOpenChange={onClose} subPage={subPage}>
      <DialogContent className="flex h-[85vh] max-w-[min(80rem,calc(100%-4rem))] flex-col">
        {!subPage && (
          <DialogTitle className="sr-only">{t("rail.agent")}</DialogTitle>
        )}
        <SoftFields>
          <div
            data-testid="agent-page"
            data-view={shownView}
            className="flex min-h-0 w-full flex-1 flex-col"
          >
            {body()}
          </div>
        </SoftFields>
      </DialogContent>
    </Dialog>
  );
}
