import { useEffect, useState } from "react";
import {
  Sparkles,
  Globe,
  LayoutList,
  Wrench,
  KeyRound,
  Check,
  Link2,
  CornerDownRight,
} from "lucide-react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { openUrl } from "@tauri-apps/plugin-opener";
import { CUSTOM_PROVIDER_ID, fetchConnectedProviders, type AiProvider } from "../ai/providers";
import { DEFAULT_AI_BASE_URL, DEFAULT_AI_MODEL } from "./useSettings";
import { SettingRow } from "./SettingRow";
import { SettingSection } from "./SettingSection";
import { Dropdown } from "./Dropdown";
import { useT } from "../i18n";

interface AssistantTabProps {
  assistantEnabled: boolean;
  toggleAssistant: () => void;
  aiProvider: string;
  aiProviders: AiProvider[];
  selectAiProvider: (value: string) => void;
  aiModel: string;
  handleAiModelChange: (value: string) => void;
  aiBaseUrl: string;
  handleAiBaseUrlChange: (value: string) => void;
  aiSystemPrompt: string;
  handleAiSystemPromptChange: (value: string) => void;
  aiInjectContext: boolean;
  toggleAiInjectContext: () => void;
  aiContextLimit: string;
  handleAiContextLimitChange: (value: string) => void;
  aiToolsEnabled: boolean;
  toggleAiTools: () => void;
  aiRenderMarkdown: boolean;
  toggleAiRenderMarkdown: () => void;
}

export function AssistantTab({
  assistantEnabled,
  toggleAssistant,
  aiProvider,
  aiProviders,
  selectAiProvider,
  aiModel,
  handleAiModelChange,
  aiBaseUrl,
  handleAiBaseUrlChange,
  aiSystemPrompt,
  handleAiSystemPromptChange,
  aiInjectContext,
  toggleAiInjectContext,
  aiContextLimit,
  handleAiContextLimitChange,
  aiToolsEnabled,
  toggleAiTools,
  aiRenderMarkdown,
  toggleAiRenderMarkdown,
}: AssistantTabProps) {
  const t = useT();
  const [connected, setConnected] = useState<string[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [connecting, setConnecting] = useState<string | null>(null);
  const [keyDrafts, setKeyDrafts] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState<string | null>(null);
  const [errors, setErrors] = useState<Record<string, string>>({});

  useEffect(() => {
    let alive = true;
    const refresh = fetchConnectedProviders().then((ids) => {
      if (!alive) return;
      setConnected(ids);
      setLoaded(true);
    });
    const unlistenP = listen("ai-connections-changed", () => {
      fetchConnectedProviders().then((ids) => {
        if (!alive) return;
        setConnected(ids);
        setLoaded(true);
      });
    });
    return () => {
      alive = false;
      unlistenP.then((fn) => fn());
      void refresh;
    };
  }, []);

  const customSelected = aiProvider === CUSTOM_PROVIDER_ID;
  const registryProviders = aiProviders.filter((p) => p.id !== CUSTOM_PROVIDER_ID);
  const selectedProvider = aiProviders.find((p) => p.id === aiProvider);

  const setKeyDraft = (id: string, value: string) =>
    setKeyDrafts((prev) => ({ ...prev, [id]: value }));

  const saveKey = async (providerId: string) => {
    const key = (keyDrafts[providerId] ?? "").trim();
    if (!key) return;
    setBusy(providerId);
    setErrors((prev) => ({ ...prev, [providerId]: "" }));
    try {
      await invoke("ai_set_provider_key", { providerId, key });
      const ids = await fetchConnectedProviders();
      setConnected((prev) => Array.from(new Set([...prev, providerId, ...ids])));
      setConnecting(null);
      setKeyDraft(providerId, "");
      // A freshly connected provider becomes the default only when the
      // previous selection was not usable.
      if (!ids.includes(aiProvider) && aiProvider !== providerId) {
        selectAiProvider(providerId);
      }
    } catch {
      setErrors((prev) => ({ ...prev, [providerId]: t("assistant.connections.error") }));
    } finally {
      setBusy(null);
    }
  };

  const disconnect = async (provider: AiProvider) => {
    setBusy(provider.id);
    setErrors((prev) => ({ ...prev, [provider.id]: "" }));
    try {
      await invoke("ai_clear_provider_key", { providerId: provider.id });
      const ids = await fetchConnectedProviders();
      setConnected(ids.filter((id) => id !== provider.id || !provider.requiresApiKey));
      if (aiProvider === provider.id) {
        const remaining = ids.filter(
          (id) => id !== provider.id && aiProviders.some((p) => p.id === id)
        );
        if (remaining.length > 0) {
          selectAiProvider(remaining[0]);
        }
      }
    } catch {
      setErrors((prev) => ({ ...prev, [provider.id]: t("assistant.connections.error") }));
    } finally {
      setBusy(null);
    }
  };

  const useKeyless = (provider: AiProvider) => {
    setConnected((prev) => (prev.includes(provider.id) ? prev : [...prev, provider.id]));
    selectAiProvider(provider.id);
  };

  const customKey = (keyDrafts[CUSTOM_PROVIDER_ID] ?? "").trim();

  const saveCustomKey = async () => {
    if (!aiBaseUrl.trim()) {
      setErrors((prev) => ({
        ...prev,
        [CUSTOM_PROVIDER_ID]: t("assistant.connections.customUrlRequired"),
      }));
      return;
    }
    setBusy(CUSTOM_PROVIDER_ID);
    setErrors((prev) => ({ ...prev, [CUSTOM_PROVIDER_ID]: "" }));
    try {
      if (customKey) {
        await invoke("ai_set_provider_key", { providerId: CUSTOM_PROVIDER_ID, key: customKey });
        const ids = await fetchConnectedProviders();
        setConnected((prev) => Array.from(new Set([...prev, CUSTOM_PROVIDER_ID, ...ids])));
        setKeyDraft(CUSTOM_PROVIDER_ID, "");
      }
      setConnected((prev) =>
        prev.includes(CUSTOM_PROVIDER_ID) ? prev : [...prev, CUSTOM_PROVIDER_ID]
      );
      selectAiProvider(CUSTOM_PROVIDER_ID);
    } catch {
      setErrors((prev) => ({
        ...prev,
        [CUSTOM_PROVIDER_ID]: t("assistant.connections.error"),
      }));
    } finally {
      setBusy(null);
    }
  };

  // Dropdown of usable providers: everything connected, plus the current
  // selection so the user sees what is active even if it lost its key.
  const providerDropdownLabel = (id: string) => {
    if (id === CUSTOM_PROVIDER_ID) return t("assistant.connections.custom");
    const p = aiProviders.find((x) => x.id === id);
    return p
      ? connected.includes(id)
        ? p.displayName
        : `${p.displayName} ${t("assistant.providerDisconnected")}`
      : id;
  };
  const connectedProviders = connected.filter((id) => aiProviders.some((p) => p.id === id));
  const providerOptions = connectedProviders.map((id) => ({
    value: id,
    label: providerDropdownLabel(id),
  }));
  const currentDisconnected = !connected.includes(aiProvider);

  return (
    <>
      <SettingSection id="assistant-connections" title={t("assistant.connections.title")} defaultOpen>
        <div className="ai-provider-hint">{t("assistant.connections.desc")}</div>
        <div className="ai-provider-list">
          {registryProviders.map((p) => {
            const isConnected = connected.includes(p.id);
            const isConnecting = connecting === p.id;
            const isSelected = aiProvider === p.id;
            return (
              <div className="ai-provider-card" key={p.id}>
                <div className="ai-provider-head">
                  <div className="ai-provider-name">{p.displayName}</div>
                  {isConnected ? (
                    <span className="ai-provider-status connected">
                      <Check size={10} strokeWidth={2.5} />
                      {t("assistant.connections.connected")}
                    </span>
                  ) : (
                    <span className="ai-provider-status" />
                  )}
                </div>
                <div className="ai-provider-meta">
                  {p.baseUrl}
                  {p.models.length > 0 && ` · ${p.models.length} ${t("assistant.connections.models")}`}
                </div>
                <div className="ai-provider-actions">
                  {isConnected ? (
                    p.requiresApiKey ? (
                      <button
                        className="ai-btn-danger"
                        disabled={busy === p.id}
                        onClick={() => void disconnect(p)}
                      >
                        {t("assistant.connections.disconnect")}
                      </button>
                    ) : (
                      <>
                        <span className="ai-provider-hint">
                          {t("assistant.connections.noKeyRequired")}
                        </span>
                        {!isSelected && (
                          <button disabled={busy === p.id} onClick={() => useKeyless(p)}>
                            {t("assistant.connections.use")}
                          </button>
                        )}
                      </>
                    )
                  ) : !p.requiresApiKey ? (
                    <button disabled={busy === p.id} onClick={() => useKeyless(p)}>
                      {t("assistant.connections.use")}
                    </button>
                  ) : isConnecting ? (
                    <div className="ai-key-form">
                      <div className="ai-key-row">
                        <input
                          type="password"
                          placeholder={t("assistant.connections.keyPlaceholder")}
                          value={keyDrafts[p.id] ?? ""}
                          spellCheck={false}
                          autoComplete="off"
                          onChange={(e) => setKeyDraft(p.id, e.target.value)}
                          onKeyDown={(e) => {
                            if (e.key === "Enter") void saveKey(p.id);
                            if (e.key === "Escape") setConnecting(null);
                          }}
                        />
                      </div>
                      <div className="ai-key-row actions">                        {p.apiKeyUrl && (
                          <a
                            href={p.apiKeyUrl}
                            onClick={(e) => {
                              e.preventDefault();
                              const url = p.apiKeyUrl;
                              if (!url) return;
                              openUrl(url).catch(() => {});
                            }}
                            className="ai-get-key"
                          >
                            <Link2 size={11} strokeWidth={2} />
                            {t("assistant.connections.getKey")}
                          </a>
                        )}
                        <button
                          disabled={busy === p.id || !(keyDrafts[p.id] ?? "").trim()}
                          onClick={() => void saveKey(p.id)}
                        >
                          {t("assistant.connections.saveKey")}
                        </button>
                        <button className="ai-btn-muted" onClick={() => setConnecting(null)}>
                          {t("assistant.connections.cancel")}
                        </button>
                      </div>
                    </div>
                  ) : (
                    <button onClick={() => setConnecting(p.id)}>
                      {t("assistant.connections.connect")}
                    </button>
                  )}
                </div>
                {errors[p.id] && <div className="ai-key-error">{errors[p.id]}</div>}
              </div>
            );
          })}

          <div className="ai-provider-card">
            <div className="ai-provider-head">
              <div className="ai-provider-name">{t("assistant.connections.custom")}</div>
              {connected.includes(CUSTOM_PROVIDER_ID) ? (
                <span className="ai-provider-status connected">
                  <Check size={10} strokeWidth={2.5} />
                  {t("assistant.connections.connected")}
                </span>
              ) : customSelected ? (
                <span className="ai-provider-status">
                  {t("assistant.connections.selected")}
                </span>
              ) : (
                <span className="ai-provider-status" />
              )}
            </div>
            <div className="ai-provider-meta">{t("assistant.connections.customDesc")}</div>
            <div className="ai-key-form">
              <div className="ai-key-row">
                <input
                  type="text"
                  value={aiBaseUrl}
                  spellCheck={false}
                  placeholder={DEFAULT_AI_BASE_URL}
                  onChange={(e) => handleAiBaseUrlChange(e.target.value)}
                />
              </div>
              <div className="ai-key-row">
                <input
                  type="password"
                  placeholder={t("assistant.connections.keyPlaceholder")}
                  value={keyDrafts[CUSTOM_PROVIDER_ID] ?? ""}
                  spellCheck={false}
                  autoComplete="off"
                  onChange={(e) => setKeyDraft(CUSTOM_PROVIDER_ID, e.target.value)}
                />
              </div>
              {errors[CUSTOM_PROVIDER_ID] && (
                <div className="ai-key-error">{errors[CUSTOM_PROVIDER_ID]}</div>
              )}
              <div className="ai-key-row actions">
                <button
                  disabled={busy === CUSTOM_PROVIDER_ID || !aiBaseUrl.trim()}
                  onClick={() => void saveCustomKey()}
                >
                  {customKey ? t("assistant.connections.saveKey") : t("assistant.connections.useCustom")}
                </button>
              </div>
            </div>
          </div>
        </div>
      </SettingSection>

      <SettingSection id="assistant-defaults" title={t("assistant.defaultModel")} defaultOpen>
        <div className="ai-provider-hint">{t("assistant.defaultModel.desc")}</div>
        {currentDisconnected && connectedProviders.length > 0 && (
          <div className="ai-provider-hint">{t("assistant.providerNotConnected")}</div>
        )}
        {loaded && connected.length === 0 && !customSelected ? (
          <div className="ai-provider-hint">{t("assistant.connections.none")}</div>
        ) : (
          <>
            <SettingRow icon={Globe} label={t("notch.assistant.provider")} divider>
              <Dropdown
                value={aiProvider}
                options={providerOptions}
                onChange={selectAiProvider}
                placeholder={t("assistant.providerNotFound")}
              />
            </SettingRow>
            {selectedProvider && selectedProvider.models.length > 0 ? (
              <SettingRow icon={LayoutList} label={t("notch.assistant.model")} divider={false}>
                <Dropdown
                  value={aiModel}
                  options={selectedProvider.models.map((m) => ({
                    value: m.id,
                    label: m.displayName,
                  }))}
                  onChange={handleAiModelChange}
                  placeholder={t("assistant.modelNotFound")}
                />
              </SettingRow>
            ) : (
              <SettingRow icon={LayoutList} label={t("notch.assistant.model")} divider={false}>
                <div className="font-input-row assistant-field-row">
                  <input
                    type="text"
                    value={aiModel}
                    spellCheck={false}
                    placeholder={DEFAULT_AI_MODEL}
                    onChange={(e) => handleAiModelChange(e.target.value)}
                  />
                </div>
              </SettingRow>
            )}
          </>
        )}
      </SettingSection>

      <SettingSection id="assistant-behaviour" title={t("assistant.behaviour")}>
        <SettingRow
          icon={Sparkles}
          label={t("notch.assistant.enable")}
          desc={t("notch.assistant.enable.desc")}
          divider={assistantEnabled}
        >
          <label className="toggle-switch">
            <input type="checkbox" checked={assistantEnabled} onChange={toggleAssistant} />
            <span className="slider"></span>
          </label>
        </SettingRow>

        {assistantEnabled && (
          <>
            <SettingRow
              icon={Wrench}
              label={t("notch.assistant.systemPrompt")}
              desc={t("notch.assistant.systemPrompt.desc")}
              divider
            >
              <div className="font-input-row assistant-field-row">
                <textarea
                  value={aiSystemPrompt}
                  rows={3}
                  style={{ resize: "vertical" }}
                  spellCheck={false}
                  placeholder={t("notch.assistant.systemPrompt.placeholder")}
                  onChange={(e) => handleAiSystemPromptChange(e.target.value)}
                />
              </div>
            </SettingRow>

            <SettingRow
              icon={Wrench}
              label={t("notch.assistant.injectContext")}
              desc={t("notch.assistant.injectContext.desc")}
              divider
            >
              <label className="toggle-switch">
                <input type="checkbox" checked={aiInjectContext} onChange={toggleAiInjectContext} />
                <span className="slider"></span>
              </label>
            </SettingRow>

            <SettingRow
              icon={Wrench}
              label={t("notch.assistant.contextLimit")}
              desc={t("notch.assistant.contextLimit.desc")}
              divider
            >
              <div className="font-input-row assistant-field-row">
                <input
                  type="text"
                  inputMode="numeric"
                  value={aiContextLimit}
                  placeholder="0"
                  spellCheck={false}
                  onChange={(e) => handleAiContextLimitChange(e.target.value)}
                />
              </div>
            </SettingRow>

            <SettingRow
              icon={KeyRound}
              label={t("notch.assistant.tools")}
              desc={t("notch.assistant.tools.desc")}
              divider
            >
              <label className="toggle-switch">
                <input type="checkbox" checked={aiToolsEnabled} onChange={toggleAiTools} />
                <span className="slider"></span>
              </label>
            </SettingRow>

            <SettingRow
              icon={Wrench}
              label={t("notch.assistant.renderMarkdown")}
              desc={t("notch.assistant.renderMarkdown.desc")}
              divider={false}
            >
              <label className="toggle-switch">
                <input type="checkbox" checked={aiRenderMarkdown} onChange={toggleAiRenderMarkdown} />
                <span className="slider"></span>
              </label>
            </SettingRow>
          </>
        )}
      </SettingSection>

      <SettingSection id="assistant-shortcut" title={t("assistant.shortcut")}>
        <SettingRow
          icon={CornerDownRight}
          label={t("notch.assistant.hotkey")}
          desc={t("notch.assistant.hotkey.desc")}
          divider={false}
        />
      </SettingSection>
    </>
  );
}
