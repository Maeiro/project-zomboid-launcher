import { useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { check, type Update as TauriUpdate } from "@tauri-apps/plugin-updater";
import { translate, type Language, type TranslationValues } from "./i18n";
import heroImage from "./assets/pz-hero.webp";
import logoImage from "./assets/pz-logo.png";
import "./App.css";

type LauncherStatus = {
  installDir: string;
  installed: boolean;
  busy: boolean;
};

type LauncherSettings = {
  language: Language;
  modsDir: string;
  customModsDir: boolean;
  launchScript: string;
  customLaunchScript: boolean;
  gameArchiveUrl: string;
  customGameArchiveUrl: boolean;
  modsArchiveUrl: string;
  customModsArchiveUrl: boolean;
};

type InstallProgress = {
  stage: "downloading" | "extracting" | "installing" | "removing" | "complete";
  completed: number;
  total: number;
};

type ModInstallSummary = {
  folderName: string;
  id: string;
  name: string;
  version: string | null;
  supportedBuilds: string[];
};

type InstalledMod = ModInstallSummary & {
  hasThumbnail: boolean;
  inLastPackage: boolean;
};

type InstalledModsSnapshot = {
  mods: InstalledMod[];
  packageKnown: boolean;
};

type InstallModsResult = {
  mods: ModInstallSummary[];
  packageManifestSaved: boolean;
};

type ModPackageUpdateStatus = {
  state: "unknown" | "upToDate" | "updateAvailable" | "unavailable";
};

type RemoveModsResult = {
  removed: string[];
  failed: { folderName: string; reason: string }[];
};

type Page = "game" | "mods" | "settings";
type Operation = "game" | "mods" | "remove" | null;
type ModFilter = "all" | "package" | "outside";
type AppUpdateState = "checking" | "current" | "available" | "installing" | "restarting" | "error";

const previewMods: InstalledModsSnapshot = {
  packageKnown: true,
  mods: [
    {
      folderName: "FieldRepairs",
      id: "FieldRepairs",
      name: "Field Repairs",
      version: "1.3.1",
      supportedBuilds: ["42"],
      hasThumbnail: false,
      inLastPackage: true,
    },
    {
      folderName: "ZombieBuddy",
      id: "ZombieBuddy",
      name: "ZombieBuddy",
      version: "0.3.0",
      supportedBuilds: ["41", "42"],
      hasThumbnail: false,
      inLastPackage: true,
    },
    {
      folderName: "ExtraDecor",
      id: "ExtraDecor",
      name: "Extra Decor",
      version: null,
      supportedBuilds: ["42"],
      hasThumbnail: false,
      inLastPackage: false,
    },
  ],
};

function formatFileSize(bytes: number, language: Language) {
  const gigabyte = 1_000_000_000;
  const value = bytes >= gigabyte ? bytes / gigabyte : bytes / 1_000_000;
  const unit = bytes >= gigabyte ? "GB" : "MB";
  return value.toLocaleString(language, { minimumFractionDigits: 1, maximumFractionDigits: 1 }) + " " + unit;
}

function progressPercent(progress: InstallProgress | null) {
  if (!progress || progress.total <= 0) return 0;
  return Math.min(100, Math.round((progress.completed / progress.total) * 100));
}

function App() {
  const preview = import.meta.env.DEV
    ? new URLSearchParams(window.location.search).get("preview")
    : null;
  const launchPreview = preview === "launching" || preview === "ready";
  const modsPreview = preview === "mods";
  const previewMode = launchPreview || modsPreview;
  const [language, setLanguage] = useState<Language>("en");
  const t = (source: string, values?: TranslationValues) => translate(language, source, values);
  const [status, setStatus] = useState<LauncherStatus | null>(
    previewMode
      ? {
          installDir: "C:\\Users\\Usuario\\Games\\ProjectZomboid",
          installed: true,
          busy: false,
        }
      : null,
  );
  const [modsPath, setModsPath] = useState<string | null>(
    previewMode ? "C:\\Users\\Usuario\\Zomboid\\mods" : null,
  );
  const [launcherSettings, setLauncherSettings] = useState<LauncherSettings | null>(
    previewMode
      ? {
          language: "en",
          modsDir: "C:\\Users\\Usuario\\Zomboid\\mods",
          customModsDir: false,
          launchScript: "C:\\Users\\Usuario\\Games\\ProjectZomboid\\Start-PZ-NoSteam.cmd",
          customLaunchScript: false,
          gameArchiveUrl: "https://drive.google.com/file/d/preview-game-package/view",
          customGameArchiveUrl: false,
          modsArchiveUrl: "https://drive.google.com/file/d/preview-mods-package/view",
          customModsArchiveUrl: false,
        }
      : null,
  );
  const [settingsBusy, setSettingsBusy] = useState(false);
  const [page, setPage] = useState<Page>(modsPreview ? "mods" : "game");
  const [modsLibrary, setModsLibrary] = useState<InstalledModsSnapshot | null>(
    modsPreview ? previewMods : null,
  );
  const [modsLoading, setModsLoading] = useState(false);
  const [packageVersion, setPackageVersion] = useState<ModPackageUpdateStatus>(
    modsPreview ? { state: "updateAvailable" } : { state: "unknown" },
  );
  const [checkingPackageVersion, setCheckingPackageVersion] = useState(false);
  const [showOutdatedModsPrompt, setShowOutdatedModsPrompt] = useState(false);
  const packageCheckPromiseRef = useRef<Promise<ModPackageUpdateStatus> | null>(null);
  const [appUpdateState, setAppUpdateState] = useState<AppUpdateState>(previewMode ? "current" : "checking");
  const [availableAppUpdate, setAvailableAppUpdate] = useState<TauriUpdate | null>(null);
  const [appUpdateError, setAppUpdateError] = useState("");
  const [appUpdateProgress, setAppUpdateProgress] = useState<number | null>(null);
  const appUpdateCheckRef = useRef<Promise<void> | null>(null);
  const [progress, setProgress] = useState<InstallProgress | null>(null);
  const [operation, setOperation] = useState<Operation>(null);
  const [launching, setLaunching] = useState(preview === "launching");
  const [cancelling, setCancelling] = useState(false);
  const [message, setMessage] = useState("");
  const [messageType, setMessageType] = useState<"error" | "success" | "warning">("success");

  async function refreshStatus() {
    const next = await invoke<LauncherStatus>("get_status");
    setStatus(next);
  }

  async function refreshInstalledMods() {
    setModsLoading(true);
    try {
      const snapshot = await invoke<InstalledModsSnapshot>("get_installed_mods");
      setModsLibrary(snapshot);
    } finally {
      setModsLoading(false);
    }
  }

  async function checkPackageVersion(): Promise<ModPackageUpdateStatus> {
    if (previewMode) return packageVersion;
    if (packageCheckPromiseRef.current) return packageCheckPromiseRef.current;

    setCheckingPackageVersion(true);
    const request = invoke<ModPackageUpdateStatus>("check_mods_package_update")
      .catch(() => ({ state: "unavailable" }) as const)
      .then((status) => {
        setPackageVersion(status);
        return status;
      });
    packageCheckPromiseRef.current = request;

    try {
      return await request;
    } finally {
      packageCheckPromiseRef.current = null;
      setCheckingPackageVersion(false);
    }
  }

  function checkAppUpdate(): Promise<void> {
    if (previewMode) return Promise.resolve();
    if (appUpdateCheckRef.current) return appUpdateCheckRef.current;

    setAppUpdateState("checking");
    setAppUpdateError("");
    const request = check()
      .then((update) => {
        setAvailableAppUpdate(update);
        setAppUpdateProgress(null);
        setAppUpdateState(update ? "available" : "current");
      })
      .catch((error: unknown) => {
        setAvailableAppUpdate(null);
        setAppUpdateError(String(error));
        setAppUpdateState("error");
      })
      .finally(() => {
        appUpdateCheckRef.current = null;
      });
    appUpdateCheckRef.current = request;
    return request;
  }

  async function installAppUpdate() {
    if (!availableAppUpdate || import.meta.env.DEV || appUpdateState === "installing") return;

    setAppUpdateError("");
    setAppUpdateProgress(null);
    setAppUpdateState("installing");
    let downloadedBytes = 0;
    let contentLength = 0;

    try {
      await availableAppUpdate.downloadAndInstall((event) => {
        if (event.event === "Started") {
          contentLength = event.data.contentLength ?? 0;
          setAppUpdateProgress(contentLength > 0 ? 0 : null);
        } else if (event.event === "Progress") {
          downloadedBytes += event.data.chunkLength;
          if (contentLength > 0) {
            setAppUpdateProgress(Math.min(100, Math.round((downloadedBytes / contentLength) * 100)));
          }
        } else {
          setAppUpdateProgress(100);
        }
      });
      setAppUpdateState("restarting");
    } catch (error) {
      setAppUpdateError(String(error));
      setAppUpdateState("available");
    }
  }

  function handleAppUpdateClick() {
    if (appUpdateState === "available") {
      void installAppUpdate();
    } else {
      void checkAppUpdate();
    }
  }

  async function refreshMods() {
    await Promise.all([refreshInstalledMods(), checkPackageVersion()]);
  }

  useEffect(() => {
    document.documentElement.lang = language;
  }, [language]);

  useEffect(() => {
    if (previewMode) return;

    let unlisten: (() => void) | undefined;
    let disposed = false;

    listen<InstallProgress>("install-progress", (event) => {
      setProgress(event.payload);
    }).then((stop) => {
      if (disposed) stop();
      else unlisten = stop;
    });

    refreshStatus().catch(() => {
      setMessage("Não foi possível carregar o estado do launcher.");
      setMessageType("error");
    });
    invoke<LauncherSettings>("get_launcher_settings")
      .then((settings) => {
        setLauncherSettings(settings);
        setLanguage(settings.language);
        setModsPath(settings.modsDir);
      })
      .catch(() => setLauncherSettings(null));
    void checkPackageVersion();
    void checkAppUpdate();

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [previewMode]);

  async function saveLanguage(nextLanguage: Language) {
    const previousLanguage = language;
    setLanguage(nextLanguage);
    setSettingsBusy(true);
    try {
      const settings = await invoke<LauncherSettings>("set_launcher_language", {
        language: nextLanguage,
      });
      setLauncherSettings(settings);
    } catch (error) {
      setLanguage(previousLanguage);
      setMessage(String(error));
      setMessageType("error");
    } finally {
      setSettingsBusy(false);
    }
  }

  async function chooseFolder() {
    setSettingsBusy(true);
    try {
      const selected = await open({
        directory: true,
        multiple: false,
        title: t("Escolha a pasta do jogo"),
      });
      if (!selected || Array.isArray(selected)) return;
      const next = await invoke<LauncherStatus>("set_install_dir", {
        installDir: selected,
      });
      setStatus(next);
      const settings = await invoke<LauncherSettings>("get_launcher_settings");
      setLauncherSettings(settings);
      setMessage("");
    } catch {
      setMessage("Não foi possível usar essa pasta. Escolha outra e tente novamente.");
      setMessageType("error");
    } finally {
      setSettingsBusy(false);
    }
  }

  async function chooseModsFolder() {
    setSettingsBusy(true);
    try {
      const selected = await open({
        directory: true,
        multiple: false,
        title: t("Escolha a pasta para instalar os mods"),
      });
      if (!selected || Array.isArray(selected)) return;

      const settings = await invoke<LauncherSettings>("set_mods_dir", { modsDir: selected });
      setLauncherSettings(settings);
      setModsPath(settings.modsDir);
      await refreshInstalledMods();
      setMessage("Pasta de mods alterada. Os arquivos da pasta anterior não foram movidos.");
      setMessageType("success");
    } catch (error) {
      setMessage(String(error));
      setMessageType("error");
    } finally {
      setSettingsBusy(false);
    }
  }

  async function useDefaultModsFolder() {
    setSettingsBusy(true);
    try {
      const settings = await invoke<LauncherSettings>("set_mods_dir", { modsDir: null });
      setLauncherSettings(settings);
      setModsPath(settings.modsDir);
      await refreshInstalledMods();
      setMessage("Pasta padrão do perfil restaurada. Os arquivos da pasta anterior não foram movidos.");
      setMessageType("success");
    } catch (error) {
      setMessage(String(error));
      setMessageType("error");
    } finally {
      setSettingsBusy(false);
    }
  }

  async function chooseLaunchScript() {
    setSettingsBusy(true);
    try {
      const selected = await open({
        directory: false,
        multiple: false,
        title: t("Escolha o script para iniciar o jogo"),
        filters: [{ name: t("Scripts do Windows"), extensions: ["cmd", "bat"] }],
      });
      if (!selected || Array.isArray(selected)) return;

      const settings = await invoke<LauncherSettings>("set_launch_script", {
        launchScript: selected,
      });
      setLauncherSettings(settings);
      setMessage("Script de inicialização atualizado.");
      setMessageType("success");
    } catch (error) {
      setMessage(String(error));
      setMessageType("error");
    } finally {
      setSettingsBusy(false);
    }
  }

  async function useDefaultLaunchScript() {
    setSettingsBusy(true);
    try {
      const settings = await invoke<LauncherSettings>("set_launch_script", {
        launchScript: null,
      });
      setLauncherSettings(settings);
      setMessage("Script padrão restaurado: Start-PZ-NoSteam.cmd na pasta do jogo.");
      setMessageType("success");
    } catch (error) {
      setMessage(String(error));
      setMessageType("error");
    } finally {
      setSettingsBusy(false);
    }
  }

  async function saveArchiveSource(kind: "game" | "mods", url: string | null) {
    setSettingsBusy(true);
    try {
      const command = kind === "game" ? "set_game_archive_url" : "set_mods_archive_url";
      const argument = kind === "game" ? "gameArchiveUrl" : "modsArchiveUrl";
      const settings = await invoke<LauncherSettings>(command, { [argument]: url });
      setLauncherSettings(settings);
      setMessage(kind === "game" ? "Link do pacote do jogo salvo." : "Link do pacote de mods salvo.");
      setMessageType("success");
      if (kind === "mods") void checkPackageVersion();
    } catch (error) {
      setMessage(String(error));
      setMessageType("error");
    } finally {
      setSettingsBusy(false);
    }
  }

  async function launchInstalledGame() {
    const startedAt = Date.now();
    setLaunching(true);
    try {
      await invoke("launch_game");
      const remaining = 5000 - (Date.now() - startedAt);
      if (remaining > 0) {
        await new Promise<void>((resolve) => window.setTimeout(resolve, remaining));
      }
    } catch (error) {
      setMessage(String(error));
      setMessageType("error");
    } finally {
      setLaunching(false);
    }
  }

  async function start() {
    setMessage("");
    if (status?.installed) {
      setLaunching(true);
      try {
        const latestPackage = await checkPackageVersion();
        if (latestPackage.state === "updateAvailable") {
          setShowOutdatedModsPrompt(true);
          return;
        }
        await launchInstalledGame();
      } finally {
        setLaunching(false);
      }
      return;
    }

    setOperation("game");
    setCancelling(false);
    setProgress({ stage: "downloading", completed: 0, total: 0 });
    try {
      await invoke("install_game");
      await refreshStatus();
      setMessage("Jogo instalado. Está pronto para abrir.");
      setMessageType("success");
    } catch (error) {
      const text = String(error);
      setMessage(
        text.includes("Instalação cancelada")
          ? "Instalação cancelada. Você pode tentar novamente quando quiser."
          : text,
      );
      setMessageType(text.includes("Instalação cancelada") ? "success" : "error");
    } finally {
      setOperation(null);
      setCancelling(false);
      setProgress(null);
      refreshStatus().catch(() => undefined);
    }
  }

  async function installMods() {
    setMessage("");
    setOperation("mods");
    setCancelling(false);
    setProgress({ stage: "downloading", completed: 0, total: 0 });
    try {
      const result = await invoke<InstallModsResult>("install_mods");
      const message = result.mods.length === 0
        ? "O pacote está vazio. Os mods que já estão instalados foram mantidos."
        : `${result.mods.length} mods do pacote foram instalados ou atualizados.`;
      setMessage(result.packageManifestSaved
        ? message
        : `${message} Não foi possível atualizar o filtro do pacote.`);
      setMessageType(result.packageManifestSaved ? "success" : "warning");
      try {
        await refreshMods();
      } catch {
        setMessage((current) => `${current} Não foi possível atualizar a biblioteca agora.`);
        setMessageType("warning");
      }
    } catch (error) {
      const text = String(error);
      setMessage(
        text.includes("cancelada")
          ? "Instalação cancelada. Você pode tentar novamente quando quiser."
          : text,
      );
      setMessageType(text.includes("cancelada") ? "success" : "error");
    } finally {
      setOperation(null);
      setCancelling(false);
      setProgress(null);
    }
  }

  function updateModsBeforeLaunch() {
    setShowOutdatedModsPrompt(false);
    setPage("mods");
    setMessage("");
    void installMods();
  }

  function launchWithoutUpdatingMods() {
    setShowOutdatedModsPrompt(false);
    void launchInstalledGame();
  }

  async function removeMods(folderNames: string[]): Promise<RemoveModsResult> {
    setMessage("");
    setOperation("remove");
    setProgress({ stage: "removing", completed: 0, total: folderNames.length });
    try {
      const result = await invoke<RemoveModsResult>("remove_installed_mods", {
        folderNames,
      });
      let listRefreshFailed = false;
      try {
        await refreshInstalledMods();
      } catch {
        listRefreshFailed = true;
      }
      if (result.failed.length === 0) {
        setMessage(`${result.removed.length} ${result.removed.length === 1 ? "mod removido" : "mods removidos"} da pasta local.`);
        setMessageType(listRefreshFailed ? "warning" : "success");
      } else if (result.removed.length > 0) {
        setMessage(`${result.removed.length} removidos. Falha em: ${result.failed.map((item) => `${item.folderName} (${item.reason})`).join("; ")}.`);
        setMessageType("warning");
      } else {
        setMessage(`Não foi possível remover os mods selecionados: ${result.failed.map((item) => `${item.folderName} (${item.reason})`).join("; ")}`);
        setMessageType("error");
      }
      if (listRefreshFailed) {
        setMessage((current) => `${current} Não foi possível atualizar a lista agora.`);
      }
      return result;
    } catch (error) {
      setMessage(String(error));
      setMessageType("error");
      throw error;
    } finally {
      setOperation(null);
      setProgress(null);
    }
  }

  async function cancel() {
    setCancelling(true);
    try {
      await invoke("cancel_install");
    } catch {
      setCancelling(false);
      setMessage("Não foi possível cancelar agora. Aguarde a operação terminar.");
      setMessageType("error");
    }
  }

  const busy = operation !== null;
  const appUpdating = appUpdateState === "installing" || appUpdateState === "restarting";
  const appUpdateLabel = appUpdateState === "checking"
    ? t("Verificando atualizações...")
    : appUpdateState === "available"
      ? import.meta.env.DEV
        ? t("Versão {version} disponível", { version: availableAppUpdate?.version ?? "" })
        : t("Atualizar para {version}", { version: availableAppUpdate?.version ?? "" })
      : appUpdateState === "installing"
        ? appUpdateProgress === null
          ? t("Baixando atualização...")
          : appUpdateProgress >= 100
            ? t("Instalando atualização...")
            : t("Baixando atualização · {percent}%", { percent: appUpdateProgress })
        : appUpdateState === "restarting"
          ? t("Reiniciando launcher...")
          : appUpdateState === "error"
            ? t("Tentar novamente")
            : t("Launcher atualizado");
  const appUpdateTitle = appUpdateError
    ? t("Falha na atualização: {error}", { error: t(appUpdateError) })
    : appUpdateState === "available"
      ? import.meta.env.DEV
        ? t("Há uma versão nova. Instale-a pelo launcher compilado; versões de desenvolvimento não são atualizadas.")
        : availableAppUpdate?.body
          ? t(availableAppUpdate.body)
          : t("Versão {version} disponível.", { version: availableAppUpdate?.version ?? "" })
      : appUpdateState === "current"
        ? t("O launcher está atualizado. Clique para verificar novamente.")
        : t("Verificando atualizações do launcher no GitHub.");
  const percent = progressPercent(progress);
  const progressTitle = t(progress?.stage === "installing"
    ? "Atualizando a pasta de mods"
    : progress?.stage === "removing"
      ? "Removendo mods selecionados"
    : progress?.stage === "extracting"
      ? operation === "mods" ? "Extraindo mods" : "Preparando os arquivos"
      : operation === "mods" ? "Baixando mods" : "Baixando o pacote");
  const homePackageVersion = packageVersionDisplay(packageVersion, checkingPackageVersion, language);
  const buttonLabel = launching
    ? "Iniciando o jogo..."
    : checkingPackageVersion && page === "game" && status?.installed
      ? "Verificando mods..."
    : operation === "mods"
      ? "Atualizando mods..."
    : operation === "remove"
      ? "Removendo mods..."
    : busy
      ? progress?.stage === "installing"
        ? "Finalizando..."
        : progress?.stage === "extracting"
          ? "Extraindo..."
          : "Baixando..."
      : page === "mods"
        ? "Instalar / atualizar mods"
        : status?.installed
          ? "Jogar agora"
          : "Instalar jogo";

  return (
    <main className={"launcher " + (previewMode ? "preview-mode" : "")}>
      <header className="topbar">
        <div className="brand">
          <img className="brand-logo" src={logoImage} alt="Project Zomboid" />
          <span className="brand-divider" />
          <span className="launcher-label">LAUNCHER</span>
        </div>
        <div className="topbar-actions">
          <nav className="section-tabs" role="tablist" aria-label={t("Seções do launcher")}>
            <button
              className={"section-tab " + (page === "game" ? "active" : "")}
              type="button"
              role="tab"
              aria-selected={page === "game"}
              onClick={() => {
                setPage("game");
                setMessage("");
              }}
              disabled={busy || launching || appUpdating || settingsBusy}
            >
              {t("Jogo")}
            </button>
            <button
              className={"section-tab " + (page === "mods" ? "active" : "")}
              type="button"
              role="tab"
              aria-selected={page === "mods"}
              onClick={() => {
                setPage("mods");
                setMessage("");
                if (!previewMode) {
                  void refreshMods().catch((error) => {
                    setMessage(String(error));
                    setMessageType("error");
                  });
                }
              }}
              disabled={busy || launching || appUpdating || settingsBusy}
            >
              {t("Mods")}
            </button>
            <button
              className={"section-tab " + (page === "settings" ? "active" : "")}
              type="button"
              role="tab"
              aria-selected={page === "settings"}
              onClick={() => {
                setPage("settings");
                setMessage("");
              }}
              disabled={busy || launching || appUpdating || settingsBusy}
            >
              {t("Configurações")}
            </button>
          </nav>
          <button
            className={`app-update-button ${appUpdateState}`}
            type="button"
            onClick={handleAppUpdateClick}
            disabled={appUpdateState === "checking" || appUpdating || (appUpdateState === "available" && (import.meta.env.DEV || busy || launching))}
            aria-busy={appUpdateState === "checking" || appUpdating}
            title={appUpdateTitle}
          >
            {appUpdateState === "checking" || appUpdating ? (
              <span className="button-spinner small" aria-hidden="true" />
            ) : appUpdateState === "available" ? (
              <DownloadIcon />
            ) : appUpdateState === "current" ? (
              <span className="app-update-check" aria-hidden="true">✓</span>
            ) : (
              <RefreshIcon />
            )}
            <span aria-live="polite">{appUpdateLabel}</span>
          </button>
        </div>
      </header>

      <section className={"content " + (page === "mods" ? "mods-content" : page === "settings" ? "settings-content" : "")}>
        <img className="scene-backdrop" src={heroImage} alt="" aria-hidden="true" />
        {page === "mods" ? (
          <ModsLibrary
            language={language}
            modsPath={modsPath}
            snapshot={modsLibrary}
            loading={modsLoading}
            busy={busy}
            appUpdating={appUpdating}
            operation={operation}
            progress={progress}
            progressTitle={progressTitle}
            percent={percent}
            message={message}
            messageType={messageType}
            cancelling={cancelling}
            previewMode={previewMode}
            packageVersion={packageVersion}
            checkingPackageVersion={checkingPackageVersion}
            onRefresh={() => {
              void refreshMods().catch((error) => {
                setMessage(String(error));
                setMessageType("error");
              });
            }}
            onCheckPackageVersion={() => void checkPackageVersion()}
            onInstall={() => void installMods()}
            onCancel={() => void cancel()}
            onRemove={removeMods}
          />
        ) : page === "settings" ? (
          <SettingsPage
            language={language}
            onLanguageChange={saveLanguage}
            installDir={status?.installDir ?? null}
            settings={launcherSettings}
            disabled={busy || launching || appUpdating || settingsBusy || previewMode}
            message={message}
            messageType={messageType}
            onChooseGameFolder={chooseFolder}
            onChooseModsFolder={chooseModsFolder}
            onUseDefaultModsFolder={useDefaultModsFolder}
            onChooseLaunchScript={chooseLaunchScript}
            onUseDefaultLaunchScript={useDefaultLaunchScript}
            onSaveGameArchiveUrl={(url) => saveArchiveSource("game", url)}
            onResetGameArchiveUrl={() => saveArchiveSource("game", null)}
            onSaveModsArchiveUrl={(url) => saveArchiveSource("mods", url)}
            onResetModsArchiveUrl={() => saveArchiveSource("mods", null)}
          />
        ) : (
        <section
          className="launch-panel"
          aria-label={t("Project Zomboid")}
        >
          <div className="launch-status">
            <span className={"state-dot " + (status?.installed ? "ready" : "")} />
            <h1 className="panel-title">
              {status?.installed ? t("Pronto para jogar") : t("Instale o jogo")}
            </h1>
          </div>
          <div className="folder-row">
            <div className="folder-icon" aria-hidden="true">
              <svg viewBox="0 0 24 24">
                <path d="M3.5 6.5h6l2 2h9v9a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z" />
                <path d="M3.5 9h17" />
              </svg>
            </div>
            <div className="folder-copy">
              <span>{t("Pasta do jogo")}</span>
              <strong title={status?.installDir}>{status?.installDir ?? t("Carregando...")}</strong>
            </div>
            <button
              className="folder-button"
              type="button"
              onClick={chooseFolder}
              disabled={busy || launching || appUpdating || settingsBusy || previewMode}
              aria-label={t("Escolher pasta do jogo")}
            >
              {t("Alterar")}
            </button>
          </div>

          <div
            className={`package-version-status home-package-version ${homePackageVersion.tone}`}
            role="status"
            aria-live="polite"
          >
            <span className="package-version-mark" aria-hidden="true">
              {checkingPackageVersion ? <span className="button-spinner small" /> : homePackageVersion.mark}
            </span>
            <span className="package-version-copy">
              <strong>{homePackageVersion.title}</strong>
              <small>{homePackageVersion.description}</small>
              <small className="home-mods-caution">{t("Feche o jogo antes de atualizar.")}</small>
            </span>
            <button
              className="home-mods-update-button"
              type="button"
              onClick={() => void installMods()}
              disabled={!modsPath || checkingPackageVersion || busy || appUpdating || previewMode}
              aria-busy={operation === "mods"}
            >
              <span>{operation === "mods" ? t("Atualizando...") : t("Atualizar mods")}</span>
              {operation === "mods" ? <span className="button-spinner small" aria-hidden="true" /> : <DownloadIcon />}
            </button>
          </div>

          {busy && progress && (
            <div className="progress-panel">
              <div className="progress-heading">
                <span>{progressTitle}</span>
                <strong>{progress.total > 0 ? `${percent}%` : "..."}</strong>
              </div>
              <div
                className="progress-track"
                role="progressbar"
                aria-valuenow={percent}
                aria-valuemin={0}
                aria-valuemax={100}
                aria-valuetext={progress.total > 0 ? `${percent}%` : t("Calculando tamanho")}
                aria-label={progressTitle}
              >
                <span style={{ width: percent + "%" }} />
              </div>
              <div className="progress-meta">
                {progress.stage === "installing" || progress.stage === "removing" ? (
                  <span>
                    {t("{completed} de {total} mods {action}", {
                      completed: progress.completed,
                      total: progress.total,
                      action: t(progress.stage === "removing" ? "removidos" : "atualizados"),
                    })}
                  </span>
                ) : (
                  <>
                    <span>
                      {formatFileSize(progress.completed, language)}{" "}
                      {t(progress.stage === "extracting" ? "extraídos" : "baixados")}
                    </span>
                    <span>{progress.total > 0 ? formatFileSize(progress.total, language) : ""}</span>
                  </>
                )}
              </div>
            </div>
          )}

          {message && (
            <div className={"message " + messageType} role={messageType === "error" ? "alert" : "status"}>
              <span className="message-mark">{messageType === "success" ? "✓" : "!"}</span>
              <span>{t(message)}</span>
            </div>
          )}

          <div className="actions">
            <button
              className="primary-button"
              type="button"
              onClick={start}
              disabled={!status || busy || launching || checkingPackageVersion || appUpdating || previewMode}
              aria-busy={busy || launching || checkingPackageVersion || appUpdating}
            >
              <span aria-live="polite">{t(buttonLabel)}</span>
              {launching || operation === "mods" || (checkingPackageVersion && page === "game" && status?.installed) ? (
                <span className="button-spinner" aria-hidden="true" />
              ) : (
                <svg viewBox="0 0 24 24" aria-hidden="true">
                  {status?.installed ? (
                    <path d="m9 5 10 7-10 7z" />
                  ) : (
                    <path d="M12 3v12m-5-5 5 5 5-5M5 17v3h14v-3" />
                  )}
                </svg>
              )}
            </button>
            {busy && operation !== "remove" && (
              <button
                className="cancel-button"
                type="button"
                onClick={cancel}
              disabled={cancelling || appUpdating || progress?.stage === "installing"}
              >
                {progress?.stage === "installing"
                  ? t("Finalizando...")
                  : cancelling
                    ? t("Cancelando...")
                    : t("Cancelar")}
              </button>
            )}
          </div>

          {!status?.installed && !busy && (
            <p className="storage-note">{t("O espaço livre é verificado antes da instalação.")}</p>
          )}
        </section>
        )}
      </section>
      {showOutdatedModsPrompt && (
        <div className="modal-backdrop">
          <section
            className="outdated-package-modal"
            role="dialog"
            aria-modal="true"
            aria-labelledby="outdated-package-title"
          >
            <span className="mods-eyebrow">{t("ATUALIZAÇÃO RECOMENDADA")}</span>
            <h2 id="outdated-package-title">{t("Há uma versão nova dos mods")}</h2>
            <p>
              {t("O pacote instalado está desatualizado. Recomendamos atualizar os mods antes de jogar para evitar problemas de compatibilidade.")}
            </p>
            <div className="modal-actions">
              <button className="folder-button" type="button" onClick={() => setShowOutdatedModsPrompt(false)}>
                {t("Voltar")}
              </button>
              <button className="folder-button play-outdated-button" type="button" onClick={launchWithoutUpdatingMods}>
                {t("Jogar assim mesmo")}
              </button>
              <button className="primary-button update-before-play-button" type="button" onClick={updateModsBeforeLaunch}>
                {t("Atualizar mods")}
                <DownloadIcon />
              </button>
            </div>
          </section>
        </div>
      )}
    </main>
  );
}

type SettingsPageProps = {
  language: Language;
  onLanguageChange: (language: Language) => void;
  installDir: string | null;
  settings: LauncherSettings | null;
  disabled: boolean;
  message: string;
  messageType: "error" | "success" | "warning";
  onChooseGameFolder: () => void;
  onChooseModsFolder: () => void;
  onUseDefaultModsFolder: () => void;
  onChooseLaunchScript: () => void;
  onUseDefaultLaunchScript: () => void;
  onSaveGameArchiveUrl: (url: string) => Promise<void>;
  onResetGameArchiveUrl: () => Promise<void>;
  onSaveModsArchiveUrl: (url: string) => Promise<void>;
  onResetModsArchiveUrl: () => Promise<void>;
};

function SettingsPage({
  language,
  onLanguageChange,
  installDir,
  settings,
  disabled,
  message,
  messageType,
  onChooseGameFolder,
  onChooseModsFolder,
  onUseDefaultModsFolder,
  onChooseLaunchScript,
  onUseDefaultLaunchScript,
  onSaveGameArchiveUrl,
  onResetGameArchiveUrl,
  onSaveModsArchiveUrl,
  onResetModsArchiveUrl,
}: SettingsPageProps) {
  const t = (source: string, values?: TranslationValues) => translate(language, source, values);
  const controlsDisabled = disabled || !settings;
  const [gameArchiveUrl, setGameArchiveUrl] = useState(settings?.gameArchiveUrl ?? "");
  const [modsArchiveUrl, setModsArchiveUrl] = useState(settings?.modsArchiveUrl ?? "");

  useEffect(() => {
    setGameArchiveUrl(settings?.gameArchiveUrl ?? "");
  }, [settings?.gameArchiveUrl]);

  useEffect(() => {
    setModsArchiveUrl(settings?.modsArchiveUrl ?? "");
  }, [settings?.modsArchiveUrl]);

  return (
    <section className="settings-panel" aria-labelledby="settings-title">
      <header className="settings-heading">
        <span className="mods-eyebrow">{t("PREFERÊNCIAS DO LAUNCHER")}</span>
        <h1 id="settings-title">{t("Configurações")}</h1>
        <p>{t("Escolha onde os arquivos ficam e como o jogo será iniciado.")}</p>
      </header>

      <div className="settings-source language-setting">
        <div className="settings-source-heading">
          <div>
            <h2>{t("Idioma da interface")}</h2>
            <p>{t("Escolha o idioma usado em toda a interface do launcher.")}</p>
          </div>
        </div>
        <label className="settings-source-field">
          <span>{t("Idioma")}</span>
          <select
            value={language}
            onChange={(event) => void onLanguageChange(event.target.value as Language)}
            disabled={controlsDisabled}
            aria-label={t("Idioma da interface")}
          >
            <option value="en">English</option>
            <option value="pt-BR">Português (Brasil)</option>
          </select>
        </label>
      </div>

      <div className="settings-row">
        <span className="settings-icon" aria-hidden="true"><FolderIcon /></span>
        <div className="settings-copy">
          <div className="settings-title-row">
            <h2>{t("Arquivos do jogo")}</h2>
            <span className="settings-badge">{t("Instalação")}</span>
          </div>
          <p>{t("O jogo, o download e os arquivos temporários usam a unidade desta pasta.")}</p>
          <strong title={installDir ?? undefined}>{installDir ?? t("Carregando pasta do jogo…")}</strong>
        </div>
        <button className="folder-button settings-action" type="button" onClick={onChooseGameFolder} disabled={controlsDisabled}>
          {t("Alterar pasta")}
        </button>
      </div>

      <div className="settings-row">
        <span className="settings-icon" aria-hidden="true"><FolderIcon /></span>
        <div className="settings-copy">
          <div className="settings-title-row">
            <h2>{t("Mods")}</h2>
            <span className="settings-badge">{t(settings?.customModsDir ? "Pasta personalizada" : "Pasta do perfil")}</span>
          </div>
          <p>{t("O pacote de mods e os arquivos temporários usam a unidade desta pasta.")}</p>
          <strong title={settings?.modsDir}>{settings?.modsDir ?? t("Carregando configurações…")}</strong>
        </div>
        <div className="settings-actions">
          <button className="folder-button settings-action" type="button" onClick={onChooseModsFolder} disabled={controlsDisabled}>
            {t("Alterar pasta")}
          </button>
          {settings?.customModsDir && (
            <button className="settings-reset" type="button" onClick={onUseDefaultModsFolder} disabled={controlsDisabled}>
              {t("Usar padrão")}
            </button>
          )}
        </div>
      </div>

      <div className="settings-row">
        <span className="settings-icon" aria-hidden="true"><ScriptIcon /></span>
        <div className="settings-copy">
          <div className="settings-title-row">
            <h2>{t("Inicialização do jogo")}</h2>
            <span className="settings-badge">{t(settings?.customLaunchScript ? "Script personalizado" : "Padrão do jogo")}</span>
          </div>
          <p>{t("Selecione um script .cmd ou .bat. Ele será executado a partir da própria pasta.")}</p>
          <strong title={settings?.launchScript}>{settings?.launchScript ?? t("Carregando configurações…")}</strong>
        </div>
        <div className="settings-actions">
          <button className="folder-button settings-action" type="button" onClick={onChooseLaunchScript} disabled={controlsDisabled}>
            {t("Escolher script")}
          </button>
          {settings?.customLaunchScript && (
            <button className="settings-reset" type="button" onClick={onUseDefaultLaunchScript} disabled={controlsDisabled}>
              {t("Usar padrão")}
            </button>
          )}
        </div>
      </div>

      <div className="settings-source">
        <div className="settings-source-heading">
          <div>
            <h2>{t("Link do pacote do jogo")}</h2>
            <p>{t("Link compartilhável do Google Drive usado para baixar o ZIP do jogo.")}</p>
          </div>
          <span className="settings-badge">{t(settings?.customGameArchiveUrl ? "Personalizado" : "Padrão")}</span>
        </div>
        <form className="settings-source-control" onSubmit={(event) => {
          event.preventDefault();
          void onSaveGameArchiveUrl(gameArchiveUrl);
        }}>
          <label className="settings-source-field">
            <span>{t("Link do Google Drive")}</span>
            <input
              type="url"
              required
              value={gameArchiveUrl}
              onChange={(event) => setGameArchiveUrl(event.target.value)}
              disabled={controlsDisabled}
              aria-label={t("Link do Google Drive para o pacote do jogo")}
              spellCheck={false}
            />
          </label>
          <div className="settings-source-actions">
            <button className="folder-button" type="submit" disabled={controlsDisabled || !gameArchiveUrl.trim()}>
              {t("Salvar link")}
            </button>
            {settings?.customGameArchiveUrl && (
              <button className="settings-reset" type="button" onClick={() => void onResetGameArchiveUrl()} disabled={controlsDisabled}>
                {t("Restaurar padrão")}
              </button>
            )}
          </div>
        </form>
      </div>

      <div className="settings-source">
        <div className="settings-source-heading">
          <div>
            <h2>{t("Link do pacote de mods")}</h2>
            <p>{t("Link compartilhável do Google Drive usado para baixar e verificar atualizações dos mods.")}</p>
          </div>
          <span className="settings-badge">{t(settings?.customModsArchiveUrl ? "Personalizado" : "Padrão")}</span>
        </div>
        <form className="settings-source-control" onSubmit={(event) => {
          event.preventDefault();
          void onSaveModsArchiveUrl(modsArchiveUrl);
        }}>
          <label className="settings-source-field">
            <span>{t("Link do Google Drive")}</span>
            <input
              type="url"
              required
              value={modsArchiveUrl}
              onChange={(event) => setModsArchiveUrl(event.target.value)}
              disabled={controlsDisabled}
              aria-label={t("Link do Google Drive para o pacote de mods")}
              spellCheck={false}
            />
          </label>
          <div className="settings-source-actions">
            <button className="folder-button" type="submit" disabled={controlsDisabled || !modsArchiveUrl.trim()}>
              {t("Salvar link")}
            </button>
            {settings?.customModsArchiveUrl && (
              <button className="settings-reset" type="button" onClick={() => void onResetModsArchiveUrl()} disabled={controlsDisabled}>
                {t("Restaurar padrão")}
              </button>
            )}
          </div>
        </form>
      </div>

      <p className="settings-note">{t("Alterar uma pasta não move os arquivos que já estão no local anterior.")}</p>
      <p className="settings-note">{t("Os links precisam apontar para arquivos do Google Drive compartilhados com acesso para os usuários do launcher.")}</p>

      {message && (
        <div className={"message " + messageType} role={messageType === "error" ? "alert" : "status"}>
          <span className="message-mark">{messageType === "success" ? "✓" : "!"}</span>
          <span>{t(message)}</span>
        </div>
      )}
    </section>
  );
}

function ScriptIcon() {
  return (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <path d="M7 3.75h7l4 4v12.5H7a2 2 0 0 1-2-2V5.75a2 2 0 0 1 2-2Z" />
      <path d="M14 3.75v4h4M8.5 12h7M8.5 15h7" />
    </svg>
  );
}

type ModsLibraryProps = {
  language: Language;
  modsPath: string | null;
  snapshot: InstalledModsSnapshot | null;
  loading: boolean;
  busy: boolean;
  appUpdating: boolean;
  operation: Operation;
  progress: InstallProgress | null;
  progressTitle: string;
  percent: number;
  message: string;
  messageType: "error" | "success" | "warning";
  cancelling: boolean;
  previewMode: boolean;
  packageVersion: ModPackageUpdateStatus;
  checkingPackageVersion: boolean;
  onRefresh: () => void;
  onCheckPackageVersion: () => void;
  onInstall: () => void;
  onCancel: () => void;
  onRemove: (folderNames: string[]) => Promise<RemoveModsResult>;
};

function ModsLibrary({
  language,
  modsPath,
  snapshot,
  loading,
  busy,
  appUpdating,
  operation,
  progress,
  progressTitle,
  percent,
  message,
  messageType,
  cancelling,
  previewMode,
  packageVersion,
  checkingPackageVersion,
  onRefresh,
  onCheckPackageVersion,
  onInstall,
  onCancel,
  onRemove,
}: ModsLibraryProps) {
  const t = (source: string, values?: TranslationValues) => translate(language, source, values);
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<ModFilter>("all");
  const [selectedFolders, setSelectedFolders] = useState<string[]>([]);
  const [pendingRemoval, setPendingRemoval] = useState<InstalledMod[] | null>(null);
  const visibleSelectionRef = useRef<HTMLInputElement>(null);
  const mods = snapshot?.mods ?? [];
  const filteredMods = useMemo(() => {
    const search = query.trim().toLocaleLowerCase();
    return mods.filter((mod) => {
      const matchesSearch = !search
        || [mod.name, mod.id, mod.folderName, mod.version ?? ""]
          .some((value) => value.toLocaleLowerCase().includes(search));
      const matchesFilter = filter === "all"
        || (filter === "package" && mod.inLastPackage)
        || (filter === "outside" && !mod.inLastPackage);
      return matchesSearch && matchesFilter;
    });
  }, [filter, mods, query]);
  const selectedVisibleCount = filteredMods.filter((mod) => selectedFolders.includes(mod.folderName)).length;
  const allVisibleSelected = filteredMods.length > 0
    && selectedVisibleCount === filteredMods.length;
  const selectedMods = mods.filter((mod) => selectedFolders.includes(mod.folderName));
  const versionDisplay = packageVersionDisplay(packageVersion, checkingPackageVersion, language);

  useEffect(() => {
    if (visibleSelectionRef.current) {
      visibleSelectionRef.current.indeterminate = selectedVisibleCount > 0 && !allVisibleSelected;
    }
  }, [allVisibleSelected, selectedVisibleCount]);

  useEffect(() => {
    setSelectedFolders((current) => {
      const next = current.filter((folder) => mods.some((mod) => mod.folderName === folder));
      return next.length === current.length ? current : next;
    });
  }, [mods]);

  useEffect(() => {
    if (!snapshot?.packageKnown) setFilter("all");
  }, [snapshot?.packageKnown]);

  function toggleVisibleSelection() {
    const visibleFolders = filteredMods.map((mod) => mod.folderName);
    setSelectedFolders((current) => {
      if (allVisibleSelected) {
        return current.filter((folder) => !visibleFolders.includes(folder));
      }
      return [...new Set([...current, ...visibleFolders])];
    });
  }

  function toggleModSelection(folderName: string) {
    setSelectedFolders((current) => current.includes(folderName)
      ? current.filter((folder) => folder !== folderName)
      : [...current, folderName]);
  }

  async function confirmRemoval() {
    if (!pendingRemoval?.length) return;
    const folders = pendingRemoval.map((mod) => mod.folderName);
    setPendingRemoval(null);
    try {
      const result = await onRemove(folders);
      setSelectedFolders((current) => current.filter((folder) => !result.removed.includes(folder)));
    } catch {
      return;
    }
  }

  return (
    <section className="mods-library" aria-label={t("Biblioteca de mods instalados")}>
      <div className="mods-heading">
        <div>
          <span className="mods-eyebrow">{t("PASTA DO PERFIL")}</span>
          <h1>{t("Mods instalados")}</h1>
          <span className="mods-count">
            {loading
              ? t("Lendo a pasta de mods…")
              : t(mods.length === 1 ? "{count} mod instalado" : "{count} mods instalados", { count: mods.length })}
          </span>
        </div>
        <button className="folder-button refresh-mods" type="button" onClick={onRefresh} disabled={loading || checkingPackageVersion || busy || appUpdating || previewMode}>
          {loading ? <span className="button-spinner small" aria-hidden="true" /> : <RefreshIcon />}
          {t("Atualizar lista")}
        </button>
      </div>

      <div className="mods-path-row">
        <div className="folder-icon" aria-hidden="true"><FolderIcon /></div>
        <div className="folder-copy">
          <span>{t("Pasta de mods")}</span>
          <strong title={modsPath ?? undefined}>{modsPath ?? t("Carregando caminho…")}</strong>
        </div>
      </div>

      <div className="mods-package-row">
        <div className="package-row-copy">
          <div className={`package-version-status ${versionDisplay.tone}`} role="status" aria-live="polite">
            <span className="package-version-mark" aria-hidden="true">
              {checkingPackageVersion ? <span className="button-spinner small" /> : versionDisplay.mark}
            </span>
            <span className="package-version-copy">
              <strong>{versionDisplay.title}</strong>
              <small>{versionDisplay.description}</small>
            </span>
            {(packageVersion.state !== "unknown" || checkingPackageVersion) && (
              <button
                className="check-package-button"
                type="button"
                onClick={onCheckPackageVersion}
                disabled={checkingPackageVersion || busy || appUpdating || previewMode}
              >
                {t("Verificar")}
              </button>
            )}
          </div>
          <p>{t("Atualize todos os mods do pacote. Os que saírem dele continuam instalados até você removê-los aqui.")}</p>
        </div>
        <div className="actions">
          <button
            className="primary-button"
            type="button"
            onClick={onInstall}
            disabled={!modsPath || checkingPackageVersion || busy || appUpdating || previewMode}
            aria-busy={operation === "mods"}
          >
            <span>{operation === "mods" ? t("Atualizando mods...") : t("Instalar / atualizar pacote")}</span>
            {operation === "mods" ? <span className="button-spinner" aria-hidden="true" /> : <DownloadIcon />}
          </button>
          {busy && operation !== "remove" && (
            <button className="cancel-button" type="button" onClick={onCancel} disabled={operation === "game" || progress?.stage === "installing"}>
              {t(cancellingLabel(operation, progress, cancelling))}
            </button>
          )}
        </div>
      </div>

      {busy && progress && (
        <div className="progress-panel">
          <div className="progress-heading">
            <span>{progressTitle}</span>
            <strong>{progress.total > 0 ? `${percent}%` : "..."}</strong>
          </div>
          <div className="progress-track" role="progressbar" aria-valuenow={percent} aria-valuemin={0} aria-valuemax={100} aria-label={progressTitle}>
            <span style={{ width: percent + "%" }} />
          </div>
          <div className="progress-meta">
            {progress.stage === "installing" || progress.stage === "removing" ? (
              <span>{t("{completed} de {total} mods {action}", {
                completed: progress.completed,
                total: progress.total,
                action: t(progress.stage === "removing" ? "removidos" : "atualizados"),
              })}</span>
            ) : (
              <>
                <span>{formatFileSize(progress.completed, language)} {t(progress.stage === "extracting" ? "extraídos" : "baixados")}</span>
                <span>{progress.total > 0 ? formatFileSize(progress.total, language) : ""}</span>
              </>
            )}
          </div>
        </div>
      )}

      {message && (
        <div className={`message ${messageType}`} role={messageType === "error" ? "alert" : "status"}>
          <span className="message-mark">{messageType === "success" ? "✓" : "!"}</span>
          <span>{t(message)}</span>
        </div>
      )}

      <div className="mods-controls">
        <div className="mod-search">
          <SearchIcon />
          <input aria-label={t("Buscar mods instalados")} value={query} onChange={(event) => setQuery(event.target.value)} placeholder={t("Buscar por nome, ID ou pasta")} />
          {query && <button type="button" onClick={() => setQuery("")} aria-label={t("Limpar busca")}><CloseIcon /></button>}
        </div>
        <select value={filter} onChange={(event) => setFilter(event.target.value as ModFilter)} aria-label={t("Filtrar mods instalados")}>
          <option value="all">{t("Todos os mods")}</option>
          <option value="package" disabled={!snapshot?.packageKnown}>{t("No último pacote")}</option>
          <option value="outside" disabled={!snapshot?.packageKnown}>{t("Fora do último pacote")}</option>
        </select>
        <span className="mods-result-count">
          {t(filteredMods.length === 1 ? "{count} resultado" : "{count} resultados", { count: filteredMods.length })}
          {snapshot?.packageKnown
            ? ` · ${t("{count} selecionados", { count: selectedFolders.length })}`
            : ` · ${t("sincronize o pacote para filtrar por inclusão")}`}
        </span>
        <button className="remove-selected-button" type="button" onClick={() => setPendingRemoval(selectedMods)} disabled={!selectedMods.length || busy || appUpdating || previewMode}>
          <TrashIcon /> {t("Remover selecionados")}
        </button>
      </div>

      <div className="installed-mod-list" aria-live="polite">
        {filteredMods.length > 0 && (
          <div className="installed-mod-head">
            <input
              ref={visibleSelectionRef}
              type="checkbox"
              checked={allVisibleSelected}
              onChange={toggleVisibleSelection}
              disabled={busy || appUpdating || previewMode || filteredMods.length === 0}
              aria-label={t("Selecionar todos os mods visíveis")}
              title={t("Selecionar todos os mods visíveis")}
            />
            <span />
            <span>{t("Mod")}</span>
            <span>Builds</span>
            <span>{t("Pacote")}</span>
          </div>
        )}
        {loading ? (
          <div className="mods-empty"><span className="button-spinner" aria-hidden="true" /><strong>{t("Carregando mods instalados…")}</strong></div>
        ) : filteredMods.length === 0 ? (
          <div className="mods-empty">
            <FolderIcon />
            <strong>{t(mods.length ? "Nenhum mod corresponde ao filtro" : "Nenhum mod encontrado nesta pasta")}</strong>
            <span>{t("Instale mods pelo pacote ou confira a pasta indicada acima.")}</span>
          </div>
        ) : filteredMods.map((mod) => (
          <label className={`installed-mod-card ${selectedFolders.includes(mod.folderName) ? "selected" : ""}`} key={mod.folderName}>
            <input
              type="checkbox"
              checked={selectedFolders.includes(mod.folderName)}
              onChange={() => toggleModSelection(mod.folderName)}
              disabled={busy || appUpdating || previewMode}
              aria-label={t("Selecionar {name}", { name: mod.name })}
            />
            <InstalledModThumbnail mod={mod} previewMode={previewMode} />
            <span className="installed-mod-copy">
              <strong title={mod.name}>{mod.name}</strong>
              <small title={`${mod.id} · ${mod.folderName}`}>{mod.id} · {mod.folderName}{mod.version ? ` · v${mod.version}` : ""}</small>
            </span>
            <span className="build-list">
              {mod.supportedBuilds.length ? mod.supportedBuilds.map((build) => `B${build}`).join(" · ") : t("Não indicado")}
            </span>
            <span className={`package-badge ${snapshot?.packageKnown ? mod.inLastPackage ? "in-package" : "outside-package" : "unknown-package"}`}>
              {snapshot?.packageKnown ? mod.inLastPackage ? t("No pacote") : t("Fora do pacote") : t("Sem sincronização")}
            </span>
          </label>
        ))}
      </div>

      <p className="mods-footnote">{t("Feche o jogo antes de atualizar ou remover mods. A remoção não altera os presets salvos no jogo.")}</p>

      {pendingRemoval && (
        <div className="modal-backdrop">
          <section className="remove-mods-modal" role="dialog" aria-modal="true" aria-labelledby="remove-mods-title">
            <button className="modal-close" type="button" onClick={() => setPendingRemoval(null)} aria-label={t("Fechar")} disabled={busy || appUpdating}><CloseIcon /></button>
            <span className="mods-eyebrow">{t("ALTERAÇÃO LOCAL")}</span>
            <h2 id="remove-mods-title">{t("Remover mods selecionados?")}</h2>
            <p>{t("{count} pastas serão apagadas de Zomboid\\mods. Os presets do jogo não serão alterados.", { count: pendingRemoval.length })}</p>
            <ul className="removal-list">
              {pendingRemoval.slice(0, 12).map((mod) => <li key={mod.folderName}>{mod.name}</li>)}
              {pendingRemoval.length > 12 && <li>{t("e mais {count} mods", { count: pendingRemoval.length - 12 })}</li>}
            </ul>
            <div className="modal-actions">
              <button className="folder-button" type="button" onClick={() => setPendingRemoval(null)} disabled={busy || appUpdating}>{t("Voltar")}</button>
              <button className="remove-confirm-button" type="button" onClick={() => void confirmRemoval()} disabled={busy || appUpdating}>
                {t(pendingRemoval.length === 1 ? "Remover {count} mod" : "Remover {count} mods", { count: pendingRemoval.length })}
              </button>
            </div>
          </section>
        </div>
      )}
    </section>
  );
}

function InstalledModThumbnail({ mod, previewMode }: { mod: InstalledMod; previewMode: boolean }) {
  const [thumbnail, setThumbnail] = useState<string | null>(null);
  const [visible, setVisible] = useState(false);
  const ref = useRef<HTMLSpanElement>(null);

  useEffect(() => {
    if (!mod.hasThumbnail || previewMode || !ref.current) return;
    const observer = new IntersectionObserver(([entry]) => {
      if (entry.isIntersecting) {
        setVisible(true);
        observer.disconnect();
      }
    });
    observer.observe(ref.current);
    return () => observer.disconnect();
  }, [mod.hasThumbnail, previewMode]);

  useEffect(() => {
    if (!visible || !mod.hasThumbnail || previewMode) return;
    let disposed = false;
    invoke<string | null>("get_installed_mod_thumbnail", { folderName: mod.folderName })
      .then((value) => { if (!disposed) setThumbnail(value); })
      .catch(() => undefined);
    return () => { disposed = true; };
  }, [mod.folderName, mod.hasThumbnail, previewMode, visible]);

  return (
    <span className="installed-mod-thumbnail" ref={ref} aria-hidden="true">
      {thumbnail ? <img src={thumbnail} alt="" loading="lazy" /> : <FolderIcon />}
    </span>
  );
}

function FolderIcon() {
  return <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M3.5 6.5h6l2 2h9v9a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z" /><path d="M3.5 9h17" /></svg>;
}

function RefreshIcon() {
  return <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M20 7v5h-5M4 17v-5h5" /><path d="M6.1 9a6.5 6.5 0 0 1 10.7-2L20 12M4 12l3.2 5a6.5 6.5 0 0 0 10.7-2" /></svg>;
}

function DownloadIcon() {
  return <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 3v12m-5-5 5 5 5-5M5 17v3h14v-3" /></svg>;
}

function SearchIcon() {
  return <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="10.8" cy="10.8" r="6.3" /><path d="m16 16 4.5 4.5" /></svg>;
}

function CloseIcon() {
  return <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m6 6 12 12M18 6 6 18" /></svg>;
}

function TrashIcon() {
  return <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 7h16M9 7V4h6v3m3 0-.8 13H6.8L6 7m4 4v5m4-5v5" /></svg>;
}

function cancellingLabel(operation: Operation, progress: InstallProgress | null, cancelling: boolean) {
  if (operation === "game") return "Finalizando...";
  if (progress?.stage === "installing") return "Finalizando...";
  if (cancelling) return "Cancelando...";
  return "Cancelar";
}

function packageVersionDisplay(status: ModPackageUpdateStatus, checking: boolean, language: Language) {
  const t = (source: string) => translate(language, source);
  if (checking) {
    return {
      tone: "checking",
      mark: "",
      title: t("Verificando versão do pacote"),
      description: t("Consultando o ZIP no Google Drive."),
    };
  }

  switch (status.state) {
    case "upToDate":
      return {
        tone: "current",
        mark: "✓",
        title: t("Pacote atualizado"),
        description: t("A cópia instalada corresponde à versão do Drive."),
      };
    case "updateAvailable":
      return {
        tone: "outdated",
        mark: "↑",
        title: t("Atualização disponível"),
        description: t("O pacote no Drive mudou desde a última instalação."),
      };
    case "unavailable":
      return {
        tone: "unavailable",
        mark: "!",
        title: t("Não foi possível verificar agora"),
        description: t("Confira sua conexão ou tente novamente."),
      };
    default:
      return {
        tone: "unknown",
        mark: "i",
        title: t("Versão não registrada"),
        description: t("Atualize o pacote uma vez para ativar este aviso."),
      };
  }
}

export default App;
