import { StrictMode, useState, useEffect } from "react";
import { createRoot } from "react-dom/client";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { Effect, EffectState } from "@tauri-apps/api/window";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Settings, Palette, PanelTop, Monitor, Layers, Info, Sparkles } from "lucide-react";
import { WindowControls } from "./components/WindowControls";
import {
  useSettings,
  useFailedSaveCount,
  retryFailedSettings,
  GeneralTab,
  AppearanceTab,
  NotchTab,
  CalendarSyncPage,
  AssistantTab,
  DockTab,
  OverlaysTab,
  AboutTab,
} from "./settings/index";
import type { SettingsTab } from "./settings/index";
import { initTheme } from "./theme";
import { useT } from "./i18n";
import { InlineError } from "./components/InlineError";
import "./Settings.css";

const appWindow = getCurrentWebviewWindow();

const TABS: { id: SettingsTab; labelKey: string; icon: typeof Settings }[] = [
  { id: "general", labelKey: "tabs.general", icon: Settings },
  { id: "appearance", labelKey: "tabs.appearance", icon: Palette },
  { id: "notch", labelKey: "tabs.notch", icon: PanelTop },
  { id: "assistant", labelKey: "tabs.assistant", icon: Sparkles },
  { id: "dock", labelKey: "tabs.dock", icon: Monitor },
  { id: "overlays", labelKey: "tabs.overlays", icon: Layers },
  { id: "about", labelKey: "tabs.about", icon: Info },
];

const TAB_KEY = "nectar-settings-tab";

function remember(key: string, value: string) {
  try {
    localStorage.setItem(key, value);
  } catch {
    return;
  }
}

function parseTab(value: string | null): SettingsTab | null {
  if (!value) return null;
  if (value === "calendar-sync") return value;
  const known = TABS.find((tab) => tab.id === value);
  return known ? known.id : null;
}

function readTab(): SettingsTab {
  try {
    return parseTab(localStorage.getItem(TAB_KEY)) ?? "general";
  } catch {
    return "general";
  }
}

function SettingsApp() {
  const t = useT();
  const [activeTab, setActiveTabState] = useState<SettingsTab>(readTab);
  const setActiveTab = (next: SettingsTab) => {
    setActiveTabState(next);
    remember(TAB_KEY, next);
  };
  const settings = useSettings();
  const failedSaveCount = useFailedSaveCount();

  useEffect(() => {
    return initTheme();
  }, []);

  useEffect(() => {
    const unlisten = listen<string>("settings-navigate", (e) => {
      const parsed = parseTab(e.payload);
      if (parsed) setActiveTab(parsed);
    });
    return () => {
      unlisten.then((fn) => fn());
    };
  }, []);

  // The window is created on demand, so a navigation request made before it
  // existed is parked in Rust and collected here on mount.
  useEffect(() => {
    invoke<string | null>("take_pending_settings_tab")
      .then((tab) => {
        const parsed = parseTab(tab);
        if (parsed) setActiveTab(parsed);
      })
      .catch(() => {});
  }, []);

  useEffect(() => {
    const preventContext = (e: MouseEvent) => e.preventDefault();
    document.addEventListener("contextmenu", preventContext as any);

    appWindow.setEffects({ effects: [Effect.Acrylic], state: EffectState.Active, color: [10, 10, 15, 20] }).catch(() => {});

    return () => {
      document.removeEventListener("contextmenu", preventContext as any);
    };
  }, []);

  useEffect(() => {
    invoke("resize_settings_window", {
      width: 620 * settings.scale,
      height: 480 * settings.scale,
    }).catch(console.error);
  }, [settings.scale]);

  return (
    <div className="settings-container" style={{ zoom: settings.scale }}>
      <div className="title-bar" data-tauri-drag-region>
        <span className="title-text" data-tauri-drag-region>
          {t("settings.title")}
        </span>
        <WindowControls />
      </div>

      <div className="settings-body">
        <div className="settings-sidebar">
          {TABS.map(({ id, labelKey, icon: Icon }) => (
            <button
              key={id}
              className={`sidebar-tab ${activeTab === id || (id === "notch" && activeTab === "calendar-sync") ? "active" : ""}`}
              onClick={() => setActiveTab(id)}
            >
              <div className="sidebar-tab-icon">
                <Icon size={14} strokeWidth={1.5} />
              </div>
              <span>{t(labelKey)}</span>
            </button>
          ))}
        </div>

        <div className="settings-content">
          {failedSaveCount > 0 && (
            <InlineError
              message={t("errors.settings.saveFailed")}
              onRetry={retryFailedSettings}
              className="settings-save-error"
            />
          )}
          {activeTab === "general" && (
            <GeneralTab
              autostart={settings.autostart}
              autostartError={settings.autostartError}
              toggleAutostart={settings.toggleAutostart}
              timeFormat24h={settings.timeFormat24h}
              toggleTimeFormat24h={settings.toggleTimeFormat24h}
              legacyMode={settings.legacyMode}
              toggleLegacyMode={settings.toggleLegacyMode}
              showUpdateIndicator={settings.showUpdateIndicator}
              toggleUpdateIndicator={settings.toggleUpdateIndicator}
              lowBatteryThreshold={settings.lowBatteryThreshold}
              hasBattery={settings.hasBattery}
              handleThresholdChange={settings.handleThresholdChange}
              restartNectar={settings.restartNectar}
              quitNectar={settings.quitNectar}
            />
          )}
          {activeTab === "appearance" && (
            <AppearanceTab
              themeMode={settings.themeMode}
              handleThemeModeChange={settings.handleThemeModeChange}
              themeColor={settings.themeColor}
              handleThemeColorChange={settings.handleThemeColorChange}
              themeOpacity={settings.themeOpacity}
              handleOpacityChange={settings.handleOpacityChange}
              themeSaturation={settings.themeSaturation}
              handleSaturationChange={settings.handleSaturationChange}
              themeBrightness={settings.themeBrightness}
              handleBrightnessChange={settings.handleBrightnessChange}
              cornersEnabled={settings.cornersEnabled}
              toggleCorners={settings.toggleCorners}
              scale={settings.scale}
              handleScaleChange={settings.handleScaleChange}
              fontFamily={settings.fontFamily}
              handleFontFamilyChange={settings.handleFontFamilyChange}
            />
          )}
          {activeTab === "calendar-sync" && <CalendarSyncPage onBack={() => setActiveTab("notch")} />}
          {activeTab === "notch" && (
            <NotchTab
              onOpenCalendarSync={() => setActiveTab("calendar-sync")}
              notchMode={settings.notchMode}
              setNotchModeValue={settings.setNotchModeValue}
              monitors={settings.monitors}
              notchMonitorMode={settings.notchMonitorMode}
              setNotchMonitorModeValue={settings.setNotchMonitorModeValue}
              notchMonitorId={settings.notchMonitorId}
              setNotchMonitorIdValue={settings.setNotchMonitorIdValue}
              notchModeByMonitor={settings.notchModeByMonitor}
              setNotchModeForMonitor={settings.setNotchModeForMonitor}
              replaceNotchModes={settings.replaceNotchModesByMonitor}
              calendarEnabled={settings.calendarEnabled}
              toggleCalendar={settings.toggleCalendar}
              timerEnabled={settings.timerEnabled}
              toggleTimerEnabled={settings.toggleTimerEnabled}
              timerSoundEnabled={settings.timerSoundEnabled}
              toggleTimerSound={settings.toggleTimerSound}
              notchTimerProgress={settings.notchTimerProgress}
              toggleNotchTimerProgress={settings.toggleNotchTimerProgress}
              stopwatchEnabled={settings.stopwatchEnabled}
              toggleStopwatchEnabled={settings.toggleStopwatchEnabled}
              legacyMode={settings.legacyMode}
              dualClockEnabled={settings.dualClockEnabled}
              toggleDualClock={settings.toggleDualClock}
              dualClockZone={settings.dualClockZone}
              dualClockLabel={settings.dualClockLabel}
              selectDualClockZone={settings.selectDualClockZone}
              musicModeEnabled={settings.musicModeEnabled}
              toggleMusicMode={settings.toggleMusicMode}
              musicCompactNotch={settings.musicCompactNotch}
              toggleMusicCompactNotch={settings.toggleMusicCompactNotch}
              mediaLayout={settings.mediaLayout}
              toggleMediaLayout={settings.toggleMediaLayout}
              mediaAmbienceEnabled={settings.mediaAmbienceEnabled}
              toggleAmbience={settings.toggleAmbience}
              mediaCompactGlowEnabled={settings.mediaCompactGlowEnabled}
              toggleCompactGlow={settings.toggleCompactGlow}
              artworkThemeEnabled={settings.mediaArtworkThemeEnabled}
              toggleArtworkTheme={settings.toggleArtworkTheme}
              notchScrollVolume={settings.notchScrollVolume}
              toggleNotchScrollVolume={settings.toggleNotchScrollVolume}
              shelfPersist={settings.shelfPersist}
              toggleShelfPersist={settings.toggleShelfPersist}
              rememberMode={settings.rememberMode}
              toggleRememberMode={settings.toggleRememberMode}
              panelControlCenter={settings.panelControlCenter}
              togglePanelControlCenter={settings.togglePanelControlCenter}
              panelShelf={settings.panelShelf}
              togglePanelShelf={settings.togglePanelShelf}
              panelOrder={settings.panelOrder}
              reorderPanels={settings.reorderPanels}
              resetPanelOrder={settings.resetPanelOrder}
              ccLayout={settings.ccLayout}
              changeCcLayout={settings.changeCcLayout}
              resetCcLayout={settings.resetCcLayout}
              weatherEnabled={settings.weatherEnabled}
              toggleWeather={settings.toggleWeather}
              weatherBlockEnabled={settings.weatherBlockEnabled}
              toggleWeatherBlock={settings.toggleWeatherBlock}
              tempUnitFahrenheit={settings.tempUnitFahrenheit}
              toggleTempUnit={settings.toggleTempUnit}
              cityName={settings.cityName}
              cityQuery={settings.cityQuery}
              setCityQuery={settings.setCityQuery}
              citySearchResults={settings.citySearchResults}
              showCityDropdown={settings.showCityDropdown}
              setShowCityDropdown={settings.setShowCityDropdown}
              selectCity={settings.selectCity}
              handleCityClear={settings.handleCityClear}
              statusWidgets={settings.statusWidgets}
              handleWidgetsChange={settings.handleWidgetsChange}
              hasBattery={settings.hasBattery}
            />
          )}
          {activeTab === "assistant" && (
            <AssistantTab
              assistantEnabled={settings.assistantEnabled}
              toggleAssistant={settings.toggleAssistant}
              aiProvider={settings.aiProvider}
              aiProviders={settings.aiProviders}
              selectAiProvider={settings.selectAiProvider}
              aiModel={settings.aiModel}
              handleAiModelChange={settings.handleAiModelChange}
              aiBaseUrl={settings.aiBaseUrl}
              handleAiBaseUrlChange={settings.handleAiBaseUrlChange}
              aiSystemPrompt={settings.aiSystemPrompt}
              handleAiSystemPromptChange={settings.handleAiSystemPromptChange}
              aiInjectContext={settings.aiInjectContext}
              toggleAiInjectContext={settings.toggleAiInjectContext}
              aiContextLimit={settings.aiContextLimit}
              handleAiContextLimitChange={settings.handleAiContextLimitChange}
              aiToolsEnabled={settings.aiToolsEnabled}
              toggleAiTools={settings.toggleAiTools}
              aiRenderMarkdown={settings.aiRenderMarkdown}
              toggleAiRenderMarkdown={settings.toggleAiRenderMarkdown}
            />
          )}
          {activeTab === "dock" && (
            <DockTab
              dockEnabled={settings.dockEnabled}
              toggleDock={settings.toggleDock}
              dockMode={settings.dockMode}
              setDockModeValue={settings.setDockModeValue}
              dockPreviewEnabled={settings.dockPreviewEnabled}
              toggleDockPreview={settings.toggleDockPreview}
              dockSearchEnabled={settings.dockSearchEnabled}
              toggleDockSearch={settings.toggleDockSearch}
              dockCalendarEnabled={settings.dockCalendarEnabled}
              toggleDockCalendar={settings.toggleDockCalendar}
              legacyMode={settings.legacyMode}
              dockTray={settings.dockTray}
              toggleDockTray={settings.toggleDockTray}
              dockTaskView={settings.dockTaskView}
              toggleDockTaskView={settings.toggleDockTaskView}
              dockShowDesktop={settings.dockShowDesktop}
              toggleDockShowDesktop={settings.toggleDockShowDesktop}
              dockRecycle={settings.dockRecycle}
              toggleDockRecycle={settings.toggleDockRecycle}
              dockDrives={settings.dockDrives}
              toggleDockDrive={settings.toggleDockDrive}
              dockIconOnly={settings.dockIconOnly}
              toggleDockIconOnly={settings.toggleDockIconOnly}
              dockAdaptive={settings.dockAdaptive}
              toggleDockAdaptive={settings.toggleDockAdaptive}
              startIcon={settings.startIcon}
              handleStartIconChange={settings.handleStartIconChange}
              dockWinNumberEnabled={settings.dockWinNumberEnabled}
              toggleDockWinNumber={settings.toggleDockWinNumber}
              dockMixedReorder={settings.dockMixedReorder}
              toggleDockMixedReorder={settings.toggleDockMixedReorder}
              monitors={settings.monitors}
              dockMonitorMode={settings.dockMonitorMode}
              setDockMonitorModeValue={settings.setDockMonitorModeValue}
              dockMonitorId={settings.dockMonitorId}
              setDockMonitorIdValue={settings.setDockMonitorIdValue}
              dockModeByMonitor={settings.dockModeByMonitor}
              setDockModeForMonitor={settings.setDockModeForMonitor}
              replaceDockModes={settings.replaceDockModesByMonitor}
            />
          )}
          {activeTab === "overlays" && (
            <OverlaysTab
              volumeOverlayEnabled={settings.volumeOverlayEnabled}
              toggleVolumeOverlay={settings.toggleVolumeOverlay}
              volumeEdgeEnabled={settings.volumeEdgeEnabled}
              toggleVolumeEdge={settings.toggleVolumeEdge}
              brightnessOverlayEnabled={settings.brightnessOverlayEnabled}
              toggleBrightnessOverlay={settings.toggleBrightnessOverlay}
              brightnessEdgeEnabled={settings.brightnessEdgeEnabled}
              toggleBrightnessEdge={settings.toggleBrightnessEdge}
            />
          )}
          {activeTab === "about" && (
            <AboutTab
              appVersion={settings.appVersion}
              autoUpdate={settings.autoUpdate}
              toggleAutoUpdate={settings.toggleAutoUpdate}
              prereleaseChannel={settings.prereleaseChannel}
              togglePrereleaseChannel={settings.togglePrereleaseChannel}
              updateStatus={settings.updateStatus}
              updateVersion={settings.updateVersion}
              updateErrorKind={settings.updateErrorKind}
              checkForUpdates={settings.checkForUpdates}
              installUpdate={settings.installUpdate}
              retryUpdate={settings.retryUpdate}
              exportStatus={settings.exportStatus}
              importStatus={settings.importStatus}
              handleExportSettings={settings.handleExportSettings}
              handleImportSettings={settings.handleImportSettings}
              resetStatus={settings.resetStatus}
              handleResetSettings={settings.handleResetSettings}
              uninstallStatus={settings.uninstallStatus}
              uninstallError={settings.uninstallError}
              handleUninstallNectar={settings.handleUninstallNectar}
            />
          )}
        </div>
      </div>
    </div>
  );
}

createRoot(document.getElementById("root") as HTMLElement).render(
  <StrictMode>
    <SettingsApp />
  </StrictMode>
);
