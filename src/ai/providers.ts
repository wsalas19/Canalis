import { invoke } from "@tauri-apps/api/core";

export interface AiModel {
  id: string;
  displayName: string;
  context: number;
  tools: boolean;
  vision: boolean;
}

export interface AiProvider {
  id: string;
  displayName: string;
  baseUrl: string;
  apiKeyUrl: string | null;
  requiresApiKey: boolean;
  models: AiModel[];
}

/** Not present in the backend registry; keeps the manual endpoint flow. */
export const CUSTOM_PROVIDER_ID = "custom";

/**
 * Loads the provider registry from the backend via the `ai_providers`
 * command. Called once on mount by the settings hook; callers should not
 * poll this.
 */
export async function fetchAiProviders(): Promise<AiProvider[]> {
  try {
    const providers = await invoke<AiProvider[]>("ai_providers");
    return Array.isArray(providers) ? providers : [];
  } catch (e) {
    console.error("Failed to load AI provider registry:", e);
    return [];
  }
}
