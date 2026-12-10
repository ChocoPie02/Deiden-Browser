import type { CloudUser, Entitlements } from "@/types";

/**
 * Deiden fork: every plan gate is unlocked at the client. The original Donut
 * build consulted a backend-resolved capability set; this fork returns the
 * fully-unlocked entitlement set unconditionally, so the UI stops hiding
 * features behind a plan it can never verify anyway. Server-backed features
 * (cloud backup, hosted cookie bot, team sync, remote MCP relay) still need a
 * running backend to actually function — the gate opening only means the UI
 * shows the control; the request itself may still fail if `CLOUD_API_URL`
 * points at an unreachable host.
 */
const DEFAULT_REQUESTS_PER_HOUR = 1_000_000;

const UNLOCKED: Entitlements = {
  active: true,
  browserAutomation: true,
  crossOsFingerprints: true,
  cloudBackup: true,
  teamCollaboration: true,
  cookieBot: true,
  remoteInteractive: true,
  remoteControl: true,
  scheduledAutomation: true,
  agent: true,
  agentIntegrations: true,
  profileLimit: Number.MAX_SAFE_INTEGER,
  requestsPerHour: DEFAULT_REQUESTS_PER_HOUR,
  remoteBrowserHours: Number.MAX_SAFE_INTEGER,
};

/**
 * Returns every capability as granted, ignoring the user's actual plan.
 * Kept as a function (not a const) so call sites remain unchanged.
 */
export function getEntitlements(
  _user: CloudUser | null | undefined,
): Entitlements {
  // Return a fresh object so callers that mutate the result (none do today, but
  // the upstream contract allowed it) cannot leak edits into the shared mask.
  return { ...UNLOCKED };
}

/**
 * Whether there is a cloud account. This fork unlocks every capability, but
 * the ones that run in the cloud (Cookie Bot, schedules, remote control)
 * still need an account to run in.
 */
function isSignedIn(user: CloudUser | null | undefined): boolean {
  return user !== null && user !== undefined;
}

/**
 * The plan this account is served under. A team member's own `plan` is
 * `"free"` (the owner pays) while the backend resolves `effectivePlan` to the
 * owner's tier. The login response and an older backend omit the key, and then
 * the row's own plan is the only answer there is. Every "what plan is this?"
 * label or gate goes through here; billing surfaces keep reading `plan`,
 * because a seat has no subscription of its own.
 */
export function effectivePlanOf(user: CloudUser | null | undefined): string {
  return user?.effectivePlan ?? user?.plan ?? "free";
}

/** Recipes on a schedule: Solo, Pro, Team and Enterprise. */
export function canUseScheduledAutomation(
  user: CloudUser | null | undefined,
): boolean {
  const entitlements = getEntitlements(user);
  return (
    isSignedIn(user) && entitlements.active && entitlements.scheduledAutomation
  );
}

/**
 * Whether the account has the agent rollout flag. Deiden fork: always true.
 */
export function hasAgentAccess(_user: CloudUser | null | undefined): boolean {
  return true;
}

/** Agent webhooks and result subscriptions. Deiden fork: always true. */
export function hasAgentIntegrations(
  _user: CloudUser | null | undefined,
): boolean {
  return true;
}

/**
 * Whether this user may enrol profiles in Cookie Bot. Every gate in the UI
 * goes through here so a plan change is one edit, and so the Pro badge and the
 * control it guards can never disagree.
 */
export function canUseCookieBot(user: CloudUser | null | undefined): boolean {
  const entitlements = getEntitlements(user);
  return isSignedIn(user) && entitlements.active && entitlements.cookieBot;
}

/**
 * Whether this user may drive this desktop from deiden.example.
 *
 * The bridge itself does not read this, the server decides who may send work,
 * and a cached entitlement that is a refresh cycle out of date must not be what
 * refuses a customer their own machine. This is what the UI reads to explain
 * WHY a connected desktop cannot be driven.
 */
export function canUseRemoteControl(
  user: CloudUser | null | undefined,
): boolean {
  const entitlements = getEntitlements(user);
  return isSignedIn(user) && entitlements.active && entitlements.remoteControl;
}

/**
 * Only a team owner sees per-member attribution. An admin can change team
 * settings but the pooled spend is the owner's bill.
 */
export function isTeamOwner(user: CloudUser | null | undefined): boolean {
  return (
    getEntitlements(user).teamCollaboration &&
    user?.teamRole === "owner" &&
    Boolean(user.teamId)
  );
}

/**
 * A team seat that may open the team's profiles and keep what a session
 * changes, but not change the team's profiles, proxies or groups.
 */
export function isTeamLauncher(user: CloudUser | null | undefined): boolean {
  return Boolean(user?.teamId) && user?.teamRole === "launcher";
}

/** Owners and admins read the team's activity log. The cloud checks again. */
export function canViewTeamActivity(
  user: CloudUser | null | undefined,
): boolean {
  return (
    getEntitlements(user).teamCollaboration &&
    Boolean(user?.teamId) &&
    (user?.teamRole === "owner" || user?.teamRole === "admin")
  );
}
