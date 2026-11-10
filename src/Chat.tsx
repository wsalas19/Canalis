import { StrictMode, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { Effect, EffectState } from "@tauri-apps/api/window";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { marked, Renderer } from "marked";
import Prism from "prismjs";
import { Check, ChevronDown, Plus, Search, Send, Square, Trash2 } from "lucide-react";
import { CUSTOM_PROVIDER_ID, fetchAiProviders, fetchConnectedProviders, type AiProvider } from "./ai/providers";
import { WindowControls } from "./components/WindowControls";
import { useSettingsSync } from "./hooks/useSettingsSync";
import { useT } from "./i18n";
import { initTheme } from "./theme";
import "./typography.css";
import "./Chat.css";

type Role = "user" | "assistant";

interface Message {
  id: string;
  role: Role;
  content: string;
  error?: string;
}

interface SessionRow {
  id: string;
  title: string;
  updatedAt: number;
  lastMessage: string;
}

// `chat_session` response: history plus the per-session overrides.
interface SessionDetail {
  messages: { role: Role; content: string }[];
  overrideModel?: string;
  overrideBaseUrl?: string;
  overrideProvider?: string;
}

interface ChunkEvent {
  sessionId: string;
  delta: string;
}

interface DoneEvent {
  sessionId: string;
  message?: { role?: string; content?: string } | string;
  text?: string;
  model?: string;
}

interface ErrorEvent {
  sessionId: string;
  message: string;
}

interface ToolEvent {
  sessionId: string;
  callId: string | null;
  name: string;
  status: "running" | "done" | "error";
  preview: string | null;
}

interface ConfirmCall {
  id: string;
  name: string;
  displayName: string;
  arguments: string;
}

interface ConfirmEvent {
  sessionId: string;
  calls: ConfirmCall[];
}

const BASE_URL_KEY = "nectar-ai-base-url";
const MODEL_KEY = "nectar-ai-model";
const PROVIDER_KEY = "nectar-ai-provider";
const TOOLS_KEY = "nectar-ai-tools-enabled";
const MARKDOWN_KEY = "nectar-ai-render-markdown";
const DEFAULT_BASE_URL = "https://generativelanguage.googleapis.com/v1beta/openai/";
const DEFAULT_MODEL = "gemini-3.5-flash";
const DEFAULT_PROVIDER = "google-gemini";
const MAX_INPUT_HEIGHT = 160;

const EMPTY: Message[] = [];
const appWindow = getCurrentWebviewWindow();

// Markdown is on by default; raw HTML coming from the model is dropped so the
// rendered output only contains marked-generated tags.
const mdRenderer = new Renderer();
mdRenderer.html = () => "";
marked.use({ renderer: mdRenderer, gfm: true, breaks: true });

function renderMarkdown(text: string): string {
  try {
    return marked.parse(text, { async: false }) as string;
  } catch {
    return "";
  }
}

// Rendered assistant bubble. Markdown/Prism run once per message: callers pass
// the final HTML after `chat-done`, never the intermediate streaming chunks.
// Copy buttons are attached to each <pre> here and removed on cleanup so
// re-renders never leave stale buttons behind.
function MarkdownBubble({ html, copyLabel }: { html: string; copyLabel: string }) {
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    Prism.highlightAllUnder(el);
    el.querySelectorAll("pre").forEach((pre) => {
      const button = document.createElement("button");
      button.type = "button";
      button.className = "chat-code-copy";
      button.textContent = copyLabel;
      const onClick = () => {
        const code = pre.querySelector("code");
        if (code?.textContent) navigator.clipboard?.writeText(code.textContent).catch(() => {});
        button.textContent = "✓";
        window.setTimeout(() => {
          button.textContent = copyLabel;
        }, 1200);
      };
      button.addEventListener("click", onClick);
      pre.appendChild(button);
    });
    return () => {
      el.querySelectorAll(".chat-code-copy").forEach((b) => b.remove());
    };
  }, [html, copyLabel]);

  return <div ref={ref} className="chat-bubble chat-md" dangerouslySetInnerHTML={{ __html: html }} />;
}

// Short single-line summary of tool arguments for the confirmation card:
// top-level JSON keys styled as "key: value", truncated.
function summarizeArguments(raw: string): string {
  if (!raw) return "";
  try {
    const parsed = JSON.parse(raw) as Record<string, unknown>;
    const text = Object.entries(parsed)
      .map(([key, value]) => `${key}: ${typeof value === "string" ? value : JSON.stringify(value)}`)
      .join(" · ");
    return text.length > 80 ? `${text.slice(0, 77)}…` : text;
  } catch {
    return raw.length > 80 ? `${raw.slice(0, 77)}…` : raw;
  }
}

function newId(): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") return crypto.randomUUID();
  return `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
}

function readStored(key: string, fallback: string): string {
  try {
    const value = localStorage.getItem(key);
    return value && value.trim() ? value : fallback;
  } catch {
    return fallback;
  }
}

function toChatMessages(list: Message[]): { role: Role; content: string }[] {
  return list.filter((m) => !m.error && m.content).map((m) => ({ role: m.role, content: m.content }));
}

// Human-readable name for a tool the model called.
const TOOL_NAMES: Record<string, string> = {
  calendar_summary: "Calendar",
  clipboard_text: "Clipboard",
  system_info: "System info",
  web_fetch: "Web fetch",
  open_application: "Open application",
  set_volume: "Set volume",
  set_brightness: "Set brightness",
  open_wifi_panel: "Wi-Fi panel",
  open_bluetooth_panel: "Bluetooth",
};

function ChatWindow() {
  const t = useT();
  const [baseUrl, setBaseUrl] = useState(() => readStored(BASE_URL_KEY, DEFAULT_BASE_URL));
  const [model, setModel] = useState(() => readStored(MODEL_KEY, DEFAULT_MODEL));
  const [providerId, setProviderId] = useState(
    () => readStored(PROVIDER_KEY, DEFAULT_PROVIDER),
  );

  const [sessions, setSessions] = useState<SessionRow[]>([]);
  const [sessionSearch, setSessionSearch] = useState("");
  // Sidebar search: match on title or last message, case-insensitive.
  const query = sessionSearch.trim().toLowerCase();
  const filteredSessions =
    query === ""
      ? sessions
      : sessions.filter(
          (s) =>
            (s.title || "").toLowerCase().includes(query) ||
            (s.lastMessage || "").toLowerCase().includes(query),
        );
  const [activeId, setActiveId] = useState<string | null>(null);
  const [messages, setMessages] = useState<Record<string, Message[]>>({});
  const [draft, setDraft] = useState("");
  const [streamingId, setStreamingId] = useState<string | null>(null);
  const [loadingId, setLoadingId] = useState<string | null>(null);
  const [toolsEnabled, setToolsEnabled] = useState(
    () => localStorage.getItem(TOOLS_KEY) === "true",
  );
  const [aiRenderMarkdown, setAiRenderMarkdown] = useState(
    () => localStorage.getItem(MARKDOWN_KEY) !== "false",
  );
  const [toolStatus, setToolStatus] = useState<ToolEvent | null>(null);
  const [toolCards, setToolCards] = useState<Record<string, ToolEvent[]>>({});
  const [expandedTools, setExpandedTools] = useState<Record<string, boolean>>({});
  const [pendingConfirmation, setPendingConfirmation] = useState<ConfirmEvent | null>(null);
  const [confirmDecisions, setConfirmDecisions] = useState<Record<string, boolean>>({});
  const [confirmBusy, setConfirmBusy] = useState(false);

  // Per-session overrides for provider/model/endpoint. Empty string means "no
  // override — follow the global setting".
  const [sessionOverrideModel, setSessionOverrideModel] = useState("");
  const [sessionOverrideBaseUrl, setSessionOverrideBaseUrl] = useState("");
  const [sessionOverrideProvider, setSessionOverrideProvider] = useState("");

  const [providers, setProviders] = useState<AiProvider[]>([]);
  const [connected, setConnected] = useState<string[]>([]);
  const [connectionsLoaded, setConnectionsLoaded] = useState(false);
  const [modelMenuOpen, setModelMenuOpen] = useState(false);

  const streamRef = useRef<{ sessionId: string; messageId: string } | null>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const stickRef = useRef(true);
  const modelMenuRef = useRef<HTMLDivElement>(null);

  useEffect(() => initTheme(), []);

  // Settings are the source of truth for endpoint + model; load them once and
  // follow live edits from the Settings window.
  useEffect(() => {
    invoke<Record<string, unknown>>("load_settings")
      .then((settings) => {
        const url = settings?.[BASE_URL_KEY];
        const modelId = settings?.[MODEL_KEY];
        const providerId = settings?.[PROVIDER_KEY];
        if (typeof url === "string" && url.trim()) setBaseUrl(url);
        if (typeof modelId === "string" && modelId.trim()) setModel(modelId);
        if (typeof providerId === "string" && providerId) setProviderId(providerId);
        const tools = settings?.[TOOLS_KEY];
        if (tools === true || tools === "true") setToolsEnabled(true);
        const markdown = settings?.[MARKDOWN_KEY];
        if (markdown === false) setAiRenderMarkdown(false);
        else if (markdown === "false") setAiRenderMarkdown(false);
        else if (markdown === true || markdown === "true") setAiRenderMarkdown(true);
      })
      .catch(() => {});
  }, []);

  useSettingsSync({
    [BASE_URL_KEY]: (value) => {
      if (typeof value === "string") setBaseUrl(value);
    },
    [MODEL_KEY]: (value) => {
      if (typeof value === "string") setModel(value);
    },
    [PROVIDER_KEY]: (value) => {
      if (typeof value === "string" && value) setProviderId(value);
    },
    [TOOLS_KEY]: (value) => setToolsEnabled(value === true || value === "true"),
    [MARKDOWN_KEY]: (value) => setAiRenderMarkdown(value !== false && value !== "false"),
  });

  const refreshConnections = useCallback(async () => {
    const ids = await fetchConnectedProviders();
    setConnected(ids);
    setConnectionsLoaded(true);
  }, []);

  useEffect(() => {
    const unlisten = listen<{ key: string }>("settings-changed", (e) => {
      if (e.payload?.key === PROVIDER_KEY) void refreshConnections();
    });
    return () => {
      unlisten.then((fn) => fn());
    };
  }, [refreshConnections]);

  useEffect(() => {
    let alive = true;
    fetchAiProviders().then((list) => {
      if (alive) setProviders(list);
    });
    void refreshConnections();
    const unlisten = listen("ai-connections-changed", () => {
      void refreshConnections();
    });
    return () => {
      alive = false;
      unlisten.then((fn) => fn());
    };
  }, [refreshConnections]);

  useEffect(() => {
    if (!modelMenuOpen) return;
    const onDown = (e: PointerEvent) => {
      if (!modelMenuRef.current?.contains(e.target as Node)) setModelMenuOpen(false);
    };
    document.addEventListener("pointerdown", onDown);
    return () => document.removeEventListener("pointerdown", onDown);
  }, [modelMenuOpen]);

  useEffect(() => {
    appWindow.setEffects({ effects: [Effect.Acrylic], state: EffectState.Active, color: [10, 10, 15, 20] }).catch(() => {});
    const preventContext = (e: MouseEvent) => e.preventDefault();
    document.addEventListener("contextmenu", preventContext);
    return () => document.removeEventListener("contextmenu", preventContext);
  }, []);

  const refreshSessions = useCallback(async () => {
    try {
      const rows = await invoke<SessionRow[]>("chat_sessions");
      const incoming = Array.isArray(rows) ? rows : [];
      const known = new Set(incoming.map((r) => r.id));
      setSessions((prev) => [...prev.filter((p) => !known.has(p.id)), ...incoming]);
    } catch {
      /* keep the current list */
    }
  }, []);

  useEffect(() => {
    refreshSessions();
  }, [refreshSessions]);

  useEffect(() => {
    const subs = [
      listen<ChunkEvent>("chat-chunk", ({ payload }) => {
        const stream = streamRef.current;
        if (!stream || stream.sessionId !== payload.sessionId) return;
        setMessages((prev) => {
          const list = prev[payload.sessionId];
          if (!list) return prev;
          return {
            ...prev,
            [payload.sessionId]: list.map((m) =>
              m.id === stream.messageId ? { ...m, content: m.content + payload.delta } : m,
            ),
          };
        });
      }),
      listen<ToolEvent>("chat-tool", ({ payload }) => {
        const stream = streamRef.current;
        if (!stream || stream.sessionId !== payload.sessionId) return;
        setToolStatus(payload);
        // Append on first sight, then update in place. A card is identified by
        // call_id when the provider delivered one, else by (name, running)
        // first-match: the running event arrives before the final one for the
        // same call, so it marks the slot the result lands in.
        setToolCards((prev) => {
          const list = prev[payload.sessionId] ?? [];
          const index = list.findIndex((e) =>
            payload.callId
              ? e.callId === payload.callId || (!e.callId && e.name === payload.name && e.status === "running")
              : e.callId === null && e.name === payload.name && e.status === "running",
          );
          const next =
            index >= 0
              ? list.map((e, i) => (i === index ? payload : e))
              : [...list, payload];
          return { ...prev, [payload.sessionId]: next };
        });
        // A fresh running event resets that card's expansion.
        if (payload.status === "running") {
          setExpandedTools((prev) => {
            const key = `${payload.sessionId}:${payload.callId ?? payload.name}`;
            if (!(key in prev)) return prev;
            const next = { ...prev };
            delete next[key];
            return next;
          });
        }
      }),
      listen<ConfirmEvent>("chat-confirm", ({ payload }) => {
        const stream = streamRef.current;
        if (!stream || stream.sessionId !== payload.sessionId) return;
        if (!Array.isArray(payload.calls) || payload.calls.length === 0) return;
        setPendingConfirmation({ sessionId: payload.sessionId, calls: payload.calls });
        setConfirmDecisions({});
      }),
      listen<DoneEvent>("chat-done", ({ payload }) => {
        const stream = streamRef.current;
        const messageId = stream && stream.sessionId === payload.sessionId ? stream.messageId : null;
        streamRef.current = null;
        setStreamingId(null);
        setToolStatus(null);
        setPendingConfirmation(null);
        if (messageId) {
          const payloadText =
            typeof payload.text === "string" && payload.text
              ? payload.text
              : typeof payload.message === "string"
                ? payload.message
                : typeof payload.message?.content === "string"
                  ? payload.message.content
                  : "";
          setMessages((prev) => {
            const list = prev[payload.sessionId];
            if (!list) return prev;
            return {
              ...prev,
              [payload.sessionId]: list.map((m) =>
                m.id === messageId
                  ? { ...m, content: payloadText || m.content, error: undefined }
                  : m,
              ),
            };
          });
        }
        refreshSessions();
      }),
      listen<ErrorEvent>("chat-error", ({ payload }) => {
        const stream = streamRef.current;
        if (!stream || stream.sessionId !== payload.sessionId) return;
        streamRef.current = null;
        setStreamingId(null);
        setToolStatus(null);
        setPendingConfirmation(null);
        setMessages((prev) => {
          const list = prev[payload.sessionId];
          if (!list) return prev;
          return {
            ...prev,
            [payload.sessionId]: list.map((m) =>
              m.id === stream.messageId ? { ...m, error: payload.message || "Request failed" } : m,
            ),
          };
        });
      }),
    ];

    return () => {
      subs.forEach((p) => p.then((fn) => fn()).catch(() => {}));
    };
  }, [refreshSessions]);

  const activeMessages = (activeId ? messages[activeId] : undefined) ?? EMPTY;
  const errorMessages = activeMessages.filter((m) => m.error);
  const activeError = errorMessages.length > 0 ? errorMessages[errorMessages.length - 1] : null;
  const activeSession = sessions.find((s) => s.id === activeId) ?? null;
  const busy = streamingId !== null;

  const defaultProviderId = providerId || DEFAULT_PROVIDER;
  const defaultProvider = providers.find((p) => p.id === defaultProviderId) ?? null;
  const effectiveProviderId = sessionOverrideProvider.trim() || defaultProviderId;
  const effectiveProvider = providers.find((p) => p.id === effectiveProviderId) ?? null;
  const effectiveModel = sessionOverrideModel.trim()
    || (effectiveProvider?.models.some((m) => m.id === model.trim()) ? model.trim() : effectiveProvider?.models[0]?.id)
    || model.trim()
    || DEFAULT_MODEL;
  const effectiveBaseUrl = sessionOverrideBaseUrl.trim() || effectiveProvider?.baseUrl || baseUrl.trim() || DEFAULT_BASE_URL;
  const overrideActive = Boolean(sessionOverrideProvider.trim() || sessionOverrideModel.trim() || sessionOverrideBaseUrl.trim());
  const providerConnected = connected.includes(effectiveProviderId);
  const hasAnyProvider = connected.length > 0;
  const canSend = connectionsLoaded && providerConnected;

  // If the selected/default provider has no stored key, fall back to the first
  // connected provider — but never when the user pinned a session override.
  useEffect(() => {
    if (!connectionsLoaded || providers.length === 0 || connected.length === 0) return;
    const current = sessionOverrideProvider.trim() || defaultProviderId;
    if (connected.includes(current)) return;
    if (sessionOverrideProvider.trim()) return;
    const first = providers.find((p) => p.id === connected[0]);
    if (!first) return;
    setSessionOverrideProvider(first.id);
    setSessionOverrideModel(first.models[0]?.id ?? model.trim() ?? DEFAULT_MODEL);
    setSessionOverrideBaseUrl(first.baseUrl);
  }, [connectionsLoaded, providers, connected, sessionOverrideProvider, defaultProviderId, model]);

  const providerDisplayName = (id: string) =>
    providers.find((p) => p.id === id)?.displayName ?? (id === CUSTOM_PROVIDER_ID ? t("assistant.connections.custom") : id);
  const defaultModelLabel = (() => {
    const m = defaultProvider?.models.find((x) => x.id === (model.trim() || DEFAULT_MODEL));
    return m?.displayName ?? model.trim() ?? DEFAULT_MODEL;
  })();
  const effectiveModelLabel = (() => {
    const m = effectiveProvider?.models.find((x) => x.id === effectiveModel);
    return m?.displayName ?? effectiveModel;
  })();

  const openConnections = () => {
    setModelMenuOpen(false);
    invoke("open_settings_tab", { tab: "assistant" }).catch(() => {});
  };

  const chooseModel = async (provider: AiProvider, modelId: string) => {
    const nextBaseUrl = provider.baseUrl || baseUrl.trim() || DEFAULT_BASE_URL;
    setSessionOverrideProvider(provider.id);
    setSessionOverrideModel(modelId);
    setSessionOverrideBaseUrl(nextBaseUrl);
    setModelMenuOpen(false);
    if (activeId) {
      try {
        await invoke("chat_session_override", {
          id: activeId,
          overrideModel: modelId,
          overrideBaseUrl: nextBaseUrl || null,
          overrideProvider: provider.id,
        });
      } catch {
        /* keep local state */
      }
    }
  };

  const resetOverride = async () => {
    setSessionOverrideProvider("");
    setSessionOverrideModel("");
    setSessionOverrideBaseUrl("");
    setModelMenuOpen(false);
    if (activeId) {
      try {
        await invoke("chat_session_override", {
          id: activeId,
          overrideModel: null,
          overrideBaseUrl: null,
          overrideProvider: null,
        });
      } catch {
        /* keep local state */
      }
    }
  };

  const confirmVisible =
    pendingConfirmation !== null &&
    streamingId === pendingConfirmation.sessionId &&
    activeId === pendingConfirmation.sessionId;
  // Buttons lock while the confirm invoke is in flight.
  const confirmLocked = confirmBusy;

  const decideCall = (id: string, accepted: boolean) => {
    setConfirmDecisions((prev) => ({ ...prev, [id]: accepted }));
  };

  const decideAll = (accepted: boolean) => {
    if (!pendingConfirmation) return;
    const next: Record<string, boolean> = {};
    pendingConfirmation.calls.forEach((c) => {
      next[c.id] = accepted;
    });
    setConfirmDecisions(next);
  };

  // Once every call has a decision, hand the accepted ids to Rust. Omitted or
  // false ids come back to the model as "User declined.".
  const allDecided =
    pendingConfirmation !== null &&
    pendingConfirmation.calls.length > 0 &&
    pendingConfirmation.calls.every((c) => confirmDecisions[c.id] !== undefined);
  useEffect(() => {
    if (!allDecided || !pendingConfirmation || confirmBusy) return;
    const acceptedIds = pendingConfirmation.calls
      .filter((c) => confirmDecisions[c.id])
      .map((c) => c.id);
    const sessionId = pendingConfirmation.sessionId;
    setConfirmBusy(true);
    invoke("chat_tool_confirm", { sessionId, acceptedIds })
      .catch(() => {})
      .finally(() => {
        setConfirmBusy(false);
        setPendingConfirmation(null);
        setConfirmDecisions({});
      });
  }, [allDecided, confirmBusy, confirmDecisions, pendingConfirmation]);

  const title = useMemo(() => {
    const fromRow = activeSession?.title?.trim();
    if (fromRow) return fromRow;
    const firstUser = activeMessages.find((m) => m.role === "user")?.content.split("\n")[0].trim();
    return firstUser ? firstUser.slice(0, 60) : "New chat";
  }, [activeSession, activeMessages]);

  useEffect(() => {
    const el = scrollRef.current;
    if (el && stickRef.current) el.scrollTop = el.scrollHeight;
  }, [activeMessages]);

  useEffect(() => {
    const el = inputRef.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, MAX_INPUT_HEIGHT)}px`;
  }, [draft]);

  const onScroll = () => {
    const el = scrollRef.current;
    if (!el) return;
    stickRef.current = el.scrollHeight - el.scrollTop - el.clientHeight < 48;
  };

  const startStream = async (sessionId: string, history: { role: Role; content: string }[]) => {
    const messageId = newId();
    setMessages((prev) => ({
      ...prev,
      [sessionId]: [...(prev[sessionId] ?? []), { id: messageId, role: "assistant" as Role, content: "" }],
    }));
    streamRef.current = { sessionId, messageId };
    setStreamingId(sessionId);
    setToolStatus(null);
    setPendingConfirmation(null);
    stickRef.current = true;
    try {
      await invoke("chat_send", {
        request: {
          sessionId,
          model: effectiveModel,
          baseUrl: effectiveBaseUrl,
          providerId: effectiveProviderId,
          enableTools: toolsEnabled,
          overrideModel: sessionOverrideModel.trim() || null,
          overrideBaseUrl: sessionOverrideBaseUrl.trim() || null,
          overrideProvider: sessionOverrideProvider.trim() || null,
          messages: history,
        },
      });
    } catch (e) {
      if (streamRef.current?.messageId !== messageId) return;
      streamRef.current = null;
      setStreamingId(null);
      setToolStatus(null);
      setPendingConfirmation(null);
      const message = String(e);
      setMessages((prev) => ({
        ...prev,
        [sessionId]: (prev[sessionId] ?? []).map((m) => (m.id === messageId ? { ...m, error: message } : m)),
      }));
    }
  };

  const send = () => {
    const text = draft.trim();
    if (!text || busy || !canSend || (loadingId !== null && loadingId === activeId)) return;

    const sessionId = activeId ?? newId();
    if (!activeId) {
      setActiveId(sessionId);
      setSessions((prev) => [
        {
          id: sessionId,
          title: text.split("\n")[0].slice(0, 60),
          updatedAt: Date.now(),
          lastMessage: text,
        },
        ...prev,
      ]);
    }

    const history = [...toChatMessages(messages[sessionId] ?? []), { role: "user" as Role, content: text }];
    setMessages((prev) => ({
      ...prev,
      [sessionId]: [...(prev[sessionId] ?? []), { id: newId(), role: "user" as Role, content: text }],
    }));
    setDraft("");
    stickRef.current = true;
    startStream(sessionId, history);
  };

  const cancel = () => {
    const sessionId = streamingId;
    if (!sessionId) return;
    streamRef.current = null;
    setStreamingId(null);
    setToolStatus(null);
    setPendingConfirmation(null);
    invoke("chat_cancel", { sessionId }).catch(() => {});
  };

  const retry = (messageId: string) => {
    if (!activeId || busy || !canSend) return;
    const list = messages[activeId] ?? EMPTY;
    const index = list.findIndex((m) => m.id === messageId);
    if (index < 0) return;
    const history = toChatMessages(list.slice(0, index));
    if (history.length === 0) return;
    setMessages((prev) => ({
      ...prev,
      [activeId]: (prev[activeId] ?? EMPTY).filter((m) => m.id !== messageId),
    }));
    startStream(activeId, history);
  };

  const dismissError = (messageId: string) => {
    if (!activeId) return;
    setMessages((prev) => {
      const list = prev[activeId] ?? [];
      return {
        ...prev,
        [activeId]: list
          .filter((m) => m.id !== messageId || Boolean(m.content.trim()))
          .map((m) => (m.id === messageId ? { ...m, error: undefined } : m)),
      };
    });
  };

  const dismissAllErrors = () => {
    if (!activeId) return;
    setMessages((prev) => {
      const list = prev[activeId] ?? [];
      return {
        ...prev,
        [activeId]: list
          .filter((m) => !m.error || Boolean(m.content.trim()))
          .map((m) => (m.error ? { ...m, error: undefined } : m)),
      };
    });
  };

  const openSession = async (id: string) => {
    if (id === activeId) return;
    setActiveId(id);
    setDraft("");
    stickRef.current = true;
    const cached = messages[id];
    if (!cached) setLoadingId(id);
    try {
      const detail = await invoke<SessionDetail>("chat_session", { id });
      const rows = Array.isArray(detail?.messages) ? detail.messages : [];
      setSessionOverrideModel(typeof detail?.overrideModel === "string" ? detail.overrideModel : "");
      setSessionOverrideBaseUrl(typeof detail?.overrideBaseUrl === "string" ? detail.overrideBaseUrl : "");
      const overrideProvider =
        typeof detail?.overrideProvider === "string" ? detail.overrideProvider : "";
      setSessionOverrideProvider(overrideProvider);
      // Older sessions persist a base URL without a provider; infer it by
      // normalized base URL so the picker shows the right badge.
      if (!overrideProvider && detail?.overrideBaseUrl) {
        const normalize = (value: string) => value.trim().toLowerCase().replace(/\/+$/, "");
        const target = normalize(detail.overrideBaseUrl);
        const match = providers.find((p) => normalize(p.baseUrl) === target);
        setSessionOverrideProvider(match ? match.id : "");
      }
      setMessages((prev) =>
        !cached && !prev[id]
          ? {
              ...prev,
              [id]: (Array.isArray(rows) ? rows : []).map((r) => ({
                id: newId(),
                role: r.role === "assistant" ? "assistant" : "user",
                content: typeof r.content === "string" ? r.content : "",
              })),
            }
          : prev,
      );
    } catch {
      setMessages((prev) => (prev[id] ? prev : { ...prev, [id]: [] }));
    } finally {
      if (!cached) setLoadingId((current) => (current === id ? null : current));
    }
  };

  const deleteSession = async (id: string) => {
    try {
      await invoke("chat_delete_session", { id });
    } catch {
      /* delete locally even if the backend call fails */
    }
    setSessions((prev) => prev.filter((s) => s.id !== id));
    setMessages((prev) => {
      const next = { ...prev };
      delete next[id];
      return next;
    });
    setToolCards((prev) => {
      if (!(id in prev)) return prev;
      const next = { ...prev };
      delete next[id];
      return next;
    });
    if (activeId === id) {
      setActiveId(null);
      setDraft("");
      setSessionOverrideModel("");
      setSessionOverrideBaseUrl("");
      setSessionOverrideProvider("");
    }
    if (streamingId === id) {
      streamRef.current = null;
      setStreamingId(null);
      invoke("chat_cancel", { sessionId: id }).catch(() => {});
    }
  };

  const newChat = () => {
    setActiveId(null);
    setDraft("");
    stickRef.current = true;
    // A fresh session starts without overrides.
    setSessionOverrideModel("");
    setSessionOverrideBaseUrl("");
    setSessionOverrideProvider("");
    inputRef.current?.focus();
  };

  return (
    <div className="chat">
      <div className="chat-titlebar" data-tauri-drag-region>
        <span className="chat-title-text" data-tauri-drag-region>
          AI Chat
        </span>
        <WindowControls />
      </div>

      <div className="chat-body">
          <aside className="chat-sidebar">
            <div className="chat-label">Chats</div>
            <div className="chat-session-search">
              <Search size={12} />
              <input
                type="text"
                placeholder={t("assistant.searchPlaceholder")}
                value={sessionSearch}
                onChange={(e) => setSessionSearch(e.target.value)}
                spellCheck={false}
              />
            </div>
            <ul className="chat-sessions">
              {filteredSessions.map((s) => (
                <li key={s.id} className={s.id === activeId ? "active" : ""}>
                  <button className="chat-session" onClick={() => openSession(s.id)}>
                    <span className="chat-session-title">
                      {s.id === streamingId && <span className="chat-live" />}
                      {s.title?.trim() || "Untitled"}
                    </span>
                    <span className="chat-session-sub">{s.lastMessage}</span>
                  </button>
                  <button className="chat-session-del" aria-label="Delete" onClick={() => deleteSession(s.id)}>
                    <Trash2 size={11} />
                  </button>
                </li>
              ))}
              {sessions.length === 0 && <li className="chat-muted">No chats</li>}
              {sessions.length > 0 && filteredSessions.length === 0 && (
                <li className="chat-muted">{t("assistant.noSearchResults")}</li>
              )}
            </ul>
          </aside>

          <main className="chat-main">
            <div className="chat-header">
              <div className="chat-heading">{title}</div>
              <div className="chat-header-actions">
                <button className="chat-icon labeled" onClick={newChat}>
                  <Plus size={13} /> New chat
                </button>
              </div>
            </div>

            <div className="chat-scroll" ref={scrollRef} onScroll={onScroll}>
              {!activeId && <div className="chat-empty">Start a conversation</div>}
              {loadingId !== null && loadingId === activeId && <div className="chat-empty">Loading…</div>}
              {activeMessages.map((m, index) => {
                const streamingBubble =
                  streamingId !== null && streamingId === activeId && index === activeMessages.length - 1 && m.role === "assistant";
                // Markdown runs only on completed assistant messages; while a
                // message streams we keep plain text so Prism never runs per chunk.
                const useMarkdown =
                  aiRenderMarkdown &&
                  m.role === "assistant" &&
                  !streamingBubble &&
                  !m.error;
                if (m.error && !m.content && !streamingBubble) return null;
                return (
                  <div key={m.id} className={`chat-msg ${m.role}`}>
                    {m.content && useMarkdown ? (
                      <MarkdownBubble html={renderMarkdown(m.content)} copyLabel={t("chat.copyCode")} />
                    ) : (
                      m.content && <div className="chat-bubble">{m.content}</div>
                    )}
                    {streamingBubble && !m.content && (
                      <div className="chat-bubble typing">
                        <span />
                        <span />
                        <span />
                      </div>
                    )}
                    {streamingBubble && toolStatus && (
                      <div className="chat-tool-stack">
                        {(toolCards[streamingId] ?? []).length === 0 && toolStatus && (
                          <div className="chat-tool-status">
                            {toolStatus.name} · {t(toolStatus.status === "done" ? "assistant.tool.used" : toolStatus.status === "running" ? "assistant.tool.running" : "assistant.tool.error")}
                          </div>
                        )}
                        {(toolCards[streamingId] ?? []).map((event, i) => {
                          const key = `${event.callId ?? event.name}-${i}`;
                          const expanded = expandedTools[key] === true;
                          const badge =
                            event.status === "done" ? t("assistant.tool.used") : event.status === "running" ? t("assistant.tool.running") : t("assistant.tool.error");
                          return (
                            <div key={key} className={`chat-tool-card ${event.status} ${expanded ? "chat-tool-card-expanded" : ""}`}>
                              <button
                                type="button"
                                className="chat-tool-card-header"
                                onClick={() => setExpandedTools((prev) => ({ ...prev, [key]: !expanded }))}
                              >
                                <span className="chat-tool-card-name">{TOOL_NAMES[event.name] ?? event.name}</span>
                                <span className={`chat-tool-card-badge ${event.status}`}>{badge}</span>
                                <span className="chat-tool-card-toggle" aria-hidden>{expanded ? "▾" : "▸"}</span>
                              </button>
                              {event.preview && (
                                <div className="chat-tool-card-body">{event.preview}</div>
                              )}
                            </div>
                          );
                        })}
                      </div>
                    )}
                    {streamingBubble && confirmVisible && pendingConfirmation && (
                      <div className="chat-confirm">
                        <div className="chat-confirm-title">{t("assistant.confirm.title")}</div>
                        <ul className="chat-confirm-list">
                          {pendingConfirmation.calls.map((call) => {
                            const decided = confirmDecisions[call.id] !== undefined;
                            return (
                              <li key={call.id} className="chat-confirm-call">
                                <div className="chat-confirm-info">
                                  <div className="chat-confirm-name">{call.displayName || call.name}</div>
                                  <div className="chat-confirm-args">{summarizeArguments(call.arguments)}</div>
                                </div>
                                <div className="chat-confirm-actions">
                                  <button
                                    className="chat-primary small"
                                    disabled={confirmLocked || decided}
                                    onClick={() => decideCall(call.id, true)}
                                  >
                                    {t("assistant.confirm.accept")}
                                  </button>
                                  <button
                                    className="chat-ghost small"
                                    disabled={confirmLocked || decided}
                                    onClick={() => decideCall(call.id, false)}
                                  >
                                    {t("assistant.confirm.decline")}
                                  </button>
                                </div>
                              </li>
                            );
                          })}
                        </ul>
                        <div className="chat-confirm-actions">
                          <button
                            className="chat-primary small"
                            disabled={confirmLocked}
                            onClick={() => decideAll(true)}
                          >
                            {t("assistant.confirm.acceptAll")}
                          </button>
                          <button
                            className="chat-ghost small"
                            disabled={confirmLocked}
                            onClick={() => decideAll(false)}
                          >
                            {t("assistant.confirm.declineAll")}
                          </button>
                        </div>
                      </div>
                    )}
                  </div>
                );
              })}
            </div>

            <div className="chat-composer-area">
              {activeError && (
                <div className="chat-error-banner">
                  <span className="chat-error-banner-text">{activeError.error}</span>
                  <div className="chat-error-banner-actions">
                    {errorMessages.length > 1 && (
                      <span className="chat-error-count">
                        {t("assistant.errorCount", { count: errorMessages.length })}
                      </span>
                    )}
                    <button
                      className="chat-ghost small"
                      onClick={() => retry(activeError.id)}
                      disabled={busy || !canSend}
                    >
                      {t("assistant.retry")}
                    </button>
                    <button className="chat-ghost small" onClick={() => dismissError(activeError.id)}>
                      {t("assistant.dismiss")}
                    </button>
                    {errorMessages.length > 1 && (
                      <button className="chat-ghost small" onClick={dismissAllErrors}>
                        {t("assistant.dismissAll")}
                      </button>
                    )}
                  </div>
                </div>
              )}
              {connectionsLoaded && !hasAnyProvider && (
                <div className="chat-connect-banner">
                  <span>{t("assistant.connectPrompt")}</span>
                  <button className="chat-ghost small" onClick={openConnections}>{t("assistant.openConnections")}</button>
                </div>
              )}
              {connectionsLoaded && hasAnyProvider && !providerConnected && (
                <div className="chat-connect-banner">
                  <span>{t("assistant.providerNotConnected")}</span>
                  <button className="chat-ghost small" onClick={openConnections}>{t("assistant.openConnections")}</button>
                </div>
              )}
              <div className="chat-composer-toolbar" ref={modelMenuRef}>
                <button
                  type="button"
                  className="chat-model-picker"
                  onClick={() => setModelMenuOpen((open) => !open)}
                  disabled={!hasAnyProvider}
                >
                  <span className="chat-model-picker-label">{effectiveModelLabel}</span>
                  <span className="chat-model-picker-provider">{providerDisplayName(effectiveProviderId)}</span>
                  {overrideActive && <span className="chat-model-picker-badge">{t("assistant.overrideActive")}</span>}
                  <ChevronDown size={12} />
                </button>
                {overrideActive && (
                  <button type="button" className="chat-model-reset" onClick={() => void resetOverride()}>
                    {t("assistant.useDefault")}
                  </button>
                )}
                {modelMenuOpen && (
                  <div className="chat-model-menu" role="menu">
                    <div className="chat-model-menu-head">{t("assistant.modelPicker")}</div>
                    <button
                      type="button"
                      className={`chat-model-option${overrideActive ? "" : " active"}`}
                      disabled={!connected.includes(defaultProviderId)}
                      onClick={() => void resetOverride()}
                    >
                      <span className="chat-model-option-main">{t("assistant.defaultOption")}</span>
                      <span className="chat-model-option-sub">{providerDisplayName(defaultProviderId)} · {defaultModelLabel}</span>
                      {!overrideActive && <Check size={12} />}
                    </button>
                    {providers.filter((p) => connected.includes(p.id)).map((p) => (
                      <div className="chat-model-group" key={p.id}>
                        <div className="chat-model-group-label">{p.displayName}</div>
                        {p.models.length > 0 ? (
                          p.models.map((m) => {
                            const active = effectiveProviderId === p.id && effectiveModel === m.id;
                            return (
                              <button
                                key={m.id}
                                type="button"
                                className={`chat-model-option${active ? " active" : ""}`}
                                onClick={() => void chooseModel(p, m.id)}
                              >
                                <span className="chat-model-option-main">{m.displayName}</span>
                                {active && <Check size={12} />}
                              </button>
                            );
                          })
                        ) : (
                          <button
                            type="button"
                            className="chat-model-option"
                            onClick={() => void chooseModel(p, model.trim() || DEFAULT_MODEL)}
                          >
                            <span className="chat-model-option-main">{p.displayName} · {model.trim() || DEFAULT_MODEL}</span>
                          </button>
                        )}
                      </div>
                    ))}
                    {!hasAnyProvider && <div className="chat-model-menu-empty">{t("assistant.noProviders")}</div>}
                    <button type="button" className="chat-model-menu-footer" onClick={openConnections}>
                      {t("assistant.manageConnections")}
                    </button>
                  </div>
                )}
              </div>
              <div className="chat-composer">
                <textarea
                  ref={inputRef}
                  rows={1}
                  value={draft}
                  disabled={pendingConfirmation !== null || !connectionsLoaded || !providerConnected}
                  placeholder="Message"
                  onChange={(e) => setDraft(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
                      e.preventDefault();
                      send();
                    }
                  }}
                />
                {busy ? (
                  <button className="chat-send stop" aria-label="Stop" onClick={cancel}><Square size={13} /></button>
                ) : (
                  <button
                    className="chat-send"
                    aria-label="Send"
                    onClick={send}
                    disabled={!draft.trim() || !canSend || (loadingId !== null && loadingId === activeId)}
                  >
                    <Send size={14} />
                  </button>
                )}
              </div>
            </div>
          </main>
        </div>
    </div>
  );
}

createRoot(document.getElementById("root") as HTMLElement).render(
  <StrictMode>
    <ChatWindow />
  </StrictMode>,
);
