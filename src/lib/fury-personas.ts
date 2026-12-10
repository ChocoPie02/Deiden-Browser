import type { BrowserProfile, FingerprintOS, FuryPersona } from "@/types";

/** What `list_fury_personas` answers. */
export interface FuryCatalog {
  version: string;
  personas: CatalogPersona[];
}

export type CatalogPersona = FuryPersona & {
  os: { name: string; version: string; ch_platform?: string };
  screen: { width: number; height: number };
};

/** The OS this computer runs, as a fingerprint OS. */
export const getCurrentOS = (): FingerprintOS => {
  if (typeof navigator === "undefined") return "linux";
  const platform = navigator.platform.toLowerCase();
  if (platform.includes("win")) return "windows";
  if (platform.includes("mac")) return "macos";
  return "linux";
};

/** The OS a persona claims, from its Client Hints platform. */
export const personaOs = (persona: FuryPersona): FingerprintOS | null => {
  const os = persona.os as { ch_platform?: string; name?: string } | undefined;
  const platform = String(os?.ch_platform ?? os?.name ?? "").toLowerCase();
  if (platform.startsWith("win")) return "windows";
  if (platform.startsWith("mac")) return "macos";
  if (platform.startsWith("android")) return "android";
  if (platform.startsWith("ios")) return "ios";
  if (platform.startsWith("linux")) return "linux";
  return null;
};

/** The OS a profile presents to sites: its persona's, when it has one. */
export const profileFingerprintOs = (
  profile: Pick<BrowserProfile, "fury_config">,
): FingerprintOS | null =>
  profile.fury_config ? personaOs(profile.fury_config.persona) : null;
