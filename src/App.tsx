import { useEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { check, type Update as TauriUpdate } from "@tauri-apps/plugin-updater";
import { createPortal } from "react-dom";
import {
  ArrowRight,
  CircleAlert,
  CircleArrowUp,
  CircleCheck,
  CircleX,
  Download as DownloadIcon,
  FileCode2 as ScriptIcon,
  Folder as FolderIcon,
  FolderCog,
  FolderOpen as OpenFolderIcon,
  HardDrive,
  Info,
  Package,
  Pause,
  Play,
  RefreshCw as RefreshIcon,
  Search as SearchIcon,
  Settings,
  Trash2 as TrashIcon,
  TriangleAlert,
  X as CloseIcon,
} from "lucide-react";
import { translate, type Language, type TranslationValues } from "./i18n";
import heroImage from "./assets/pz-hero.webp";
import logoImage from "./assets/pz-logo.png";
import "./App.css";

type LauncherStatus = {
  installDir: string;
  installed: boolean;
  busy: boolean;
};

type MoveInstallationResult = {
  originalRemoved: boolean;
};

type GameProcess = {
  processId: number;
  name: string;
};

type FontSize = "compact" | "standard" | "large";

type LauncherSettings = {
  language: Language;
  fontSize: FontSize;
  steamInstallDir: string | null;
  customSteamInstallDir: boolean;
  modsDir: string;
  customModsDir: boolean;
  launchScript: string;
  customLaunchScript: boolean;
  gameArchiveUrl: string;
  customGameArchiveUrl: boolean;
  modsFolderUrl: string;
  customModsFolderUrl: boolean;
  autoActivatePackageMods: boolean;
  appendPackageMods: boolean;
  autoSortModLoadOrder: boolean;
  closeLauncherOnGameStart: boolean;
  noSteamMode: boolean;
  launchViaSteam: boolean;
  pzOptimizationEnabled: boolean;
  zombieBuddyEnabled: boolean;
  pzOptimizationDetected: boolean;
  zombieBuddyDetected: boolean;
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
  presets: SavedModPreset[];
  presetError: string | null;
};

type SavedModPreset = {
  name: string;
  modIds: string[];
};

type InstallModsResult = {
  mods: ModInstallSummary[];
  packageManifestSaved: boolean;
  activeModsUpdated: boolean;
  activeModCount: number;
  activeModsError: string | null;
};

type ModPackageUpdateStatus = {
  state: "unknown" | "notInstalled" | "upToDate" | "updateAvailable" | "unavailable";
};

type RemoveModsResult = {
  removed: string[];
  failed: { folderName: string; reason: string }[];
};

type Page = "game" | "mods" | "settings";
type Operation = "game" | "mods" | "remove" | null;
type InstallationAction = "moving" | "deleting" | null;
type ModFilter = "all" | "package" | "outside";
type AppUpdateState = "checking" | "current" | "available" | "installing" | "restarting" | "error";
type GameProcessState = "checking" | "running" | "notRunning" | "unavailable";

const previewMods: InstalledModsSnapshot = {
  packageKnown: true,
  presets: [
    { name: "Client Mods v1", modIds: ["FieldRepairs", "ZombieBuddy"] },
    { name: "Vanilla Plus", modIds: ["ExtraDecor"] },
  ],
  presetError: null,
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

function pathFolderName(path: string) {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? "";
}

function displayPath(path: string) {
  const uncPrefix = "\\\\?\\UNC\\";
  const extendedPrefix = "\\\\?\\";
  if (path.startsWith(uncPrefix)) return `\\\\${path.slice(uncPrefix.length)}`;
  return path.startsWith(extendedPrefix) ? path.slice(extendedPrefix.length) : path;
}

function joinFolderPath(parent: string, folderName: string) {
  const trimmedParent = parent.replace(/[\\/]+$/, "");
  const separator = parent.includes("\\") ? "\\" : "/";
  return trimmedParent ? `${trimmedParent}${separator}${folderName}` : `${separator}${folderName}`;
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
          fontSize: "compact",
          steamInstallDir: "D:\\SteamLibrary\\steamapps\\common\\ProjectZomboid",
          customSteamInstallDir: true,
          modsDir: "C:\\Users\\Usuario\\Zomboid\\mods",
          customModsDir: false,
          launchScript: "C:\\Users\\Usuario\\Games\\ProjectZomboid\\Start-PZ-NoSteam.cmd",
          customLaunchScript: false,
          gameArchiveUrl: "https://drive.google.com/file/d/preview-game-package/view",
          customGameArchiveUrl: false,
          modsFolderUrl: "https://drive.google.com/drive/folders/1pAIjDbIxr7i2kjouTanhicFdZmQ6DqIC",
          customModsFolderUrl: false,
          autoActivatePackageMods: true,
          appendPackageMods: false,
          autoSortModLoadOrder: true,
          closeLauncherOnGameStart: false,
          noSteamMode: true,
          launchViaSteam: false,
          pzOptimizationEnabled: false,
          zombieBuddyEnabled: false,
          pzOptimizationDetected: false,
          zombieBuddyDetected: false,
        }
      : null,
  );
  const [settingsBusy, setSettingsBusy] = useState(false);
  const [launchPopoverStyle, setLaunchPopoverStyle] = useState<CSSProperties>();
  const [launchPopoverOpen, setLaunchPopoverOpen] = useState(false);
  const launchModeControlRef = useRef<HTMLDetailsElement>(null);
  const launchPopoverRef = useRef<HTMLDivElement>(null);
  const [installationAction, setInstallationAction] = useState<InstallationAction>(null);
  const [gameProcesses, setGameProcesses] = useState<GameProcess[]>([]);
  const [gameProcessState, setGameProcessState] = useState<GameProcessState>(previewMode ? "notRunning" : "checking");
  const [showForceStopConfirmation, setShowForceStopConfirmation] = useState(false);
  const [showSteamRestartConfirmation, setShowSteamRestartConfirmation] = useState(false);
  const [forceStoppingGame, setForceStoppingGame] = useState(false);
  const gameProcessCheckInFlight = useRef<Promise<void> | null>(null);
  const lastObservedGameRunning = useRef<boolean | null>(null);
  const closeLauncherOnGameStartRef = useRef(false);
  const [page, setPage] = useState<Page>(modsPreview ? "mods" : "game");
  const [modsLibrary, setModsLibrary] = useState<InstalledModsSnapshot | null>(
    modsPreview ? previewMods : null,
  );
  const [modsLoading, setModsLoading] = useState(false);
  const [packageVersion, setPackageVersion] = useState<ModPackageUpdateStatus>(
    modsPreview ? { state: "updateAvailable" } : { state: "unknown" },
  );
  const [checkingPackageVersion, setCheckingPackageVersion] = useState(false);
  const [modsPackagePrompt, setModsPackagePrompt] = useState<"install" | "update" | null>(null);
  const packageCheckPromiseRef = useRef<Promise<ModPackageUpdateStatus> | null>(null);
  const [appUpdateState, setAppUpdateState] = useState<AppUpdateState>(previewMode ? "current" : "checking");
  const [showStartupUpdateScreen, setShowStartupUpdateScreen] = useState(!previewMode);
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
  const gameIsRunning = gameProcesses.length > 0 || gameProcessState === "running";

  function positionLaunchPopover(control: HTMLDetailsElement) {
    const summary = control.querySelector("summary");
    const popover = launchPopoverRef.current;
    if (!summary || !popover) return;

    const anchor = summary.getBoundingClientRect();
    const availableAbove = Math.max(0, anchor.top - 22);
    const availableBelow = Math.max(0, window.innerHeight - anchor.bottom - 22);
    const naturalHeight = popover.scrollHeight;
    const placeAbove = availableAbove >= naturalHeight || availableAbove >= availableBelow;
    const availableSpace = placeAbove ? availableAbove : availableBelow;
    const maxHeight = Math.min(window.innerHeight - 24, Math.max(120, availableSpace));
    const height = Math.min(naturalHeight, maxHeight);
    const top = placeAbove
      ? Math.max(12, anchor.top - height - 10)
      : Math.min(window.innerHeight - height - 12, anchor.bottom + 10);

    setLaunchPopoverStyle({
      position: "fixed",
      top,
      right: Math.max(
        12,
        Math.min(window.innerWidth - Math.min(340, window.innerWidth - 24) - 12, window.innerWidth - anchor.right),
      ),
      bottom: "auto",
      maxHeight,
      overflowY: "auto",
      visibility: "visible",
    });
  }

  useEffect(() => {
    if (!launchPopoverOpen) return;

    function closeOnOutsideClick(event: PointerEvent) {
      const target = event.target;
      if (!(target instanceof Node)) return;
      if (launchModeControlRef.current?.contains(target) || launchPopoverRef.current?.contains(target)) return;

      if (launchModeControlRef.current) launchModeControlRef.current.open = false;
      setLaunchPopoverOpen(false);
      setLaunchPopoverStyle(undefined);
    }

    document.addEventListener("pointerdown", closeOnOutsideClick);
    return () => document.removeEventListener("pointerdown", closeOnOutsideClick);
  }, [launchPopoverOpen]);

  async function refreshStatus() {
    const next = await invoke<LauncherStatus>("get_status");
    setStatus(next);
  }

  async function openFolderInExplorer(folder: "game" | "mods") {
    if (previewMode) return;

    try {
      await invoke("open_configured_folder", { folder });
    } catch (error) {
      setMessage(String(error));
      setMessageType("error");
    }
  }

  function refreshGameProcesses(): Promise<void> {
    if (previewMode) return Promise.resolve();
    if (gameProcessCheckInFlight.current) return gameProcessCheckInFlight.current;

    const request = invoke<GameProcess[]>("get_running_game_processes")
      .then((processes) => {
        const isRunning = processes.length > 0;
        const startedSinceLastCheck = lastObservedGameRunning.current === false && isRunning;
        lastObservedGameRunning.current = isRunning;
        setGameProcesses(processes);
        setGameProcessState(isRunning ? "running" : "notRunning");
        if (startedSinceLastCheck && closeLauncherOnGameStartRef.current) {
          void invoke("close_launcher").catch(() => undefined);
        }
      })
      .catch(() => setGameProcessState("unavailable"))
      .finally(() => {
        gameProcessCheckInFlight.current = null;
      });
    gameProcessCheckInFlight.current = request;
    return request;
  }

  async function forceStopGame() {
    setForceStoppingGame(true);
    try {
      const stoppedCount = await invoke<number>("force_stop_game");
      setShowForceStopConfirmation(false);
      await gameProcessCheckInFlight.current;
      setGameProcesses([]);
      setGameProcessState("checking");
      await refreshGameProcesses();
      setMessage(stoppedCount ? "O jogo foi encerrado à força." : "O jogo já não está em execução.");
      setMessageType("success");
    } catch (error) {
      setShowForceStopConfirmation(false);
      setMessage(String(error));
      setMessageType("error");
    } finally {
      setForceStoppingGame(false);
    }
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
    const request = checkUpdaterWithRetry()
      .then(async (update) => {
        setAvailableAppUpdate(update);
        setAppUpdateProgress(null);
        if (update && !import.meta.env.DEV) {
          await installAppUpdate(update);
          return;
        }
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

  async function checkUpdaterWithRetry(): Promise<TauriUpdate | null> {
    let lastError: unknown;

    for (let attempt = 0; attempt < 2; attempt += 1) {
      try {
        return await check({ timeout: 15_000 });
      } catch (error) {
        lastError = error;
        if (attempt === 0) {
          await new Promise((resolve) => window.setTimeout(resolve, 1_200));
        }
      }
    }

    throw lastError;
  }

  async function installAppUpdate(update: TauriUpdate) {
    if (import.meta.env.DEV || appUpdateState === "installing") return;

    setAppUpdateError("");
    setAppUpdateProgress(null);
    setAppUpdateState("installing");
    let downloadedBytes = 0;
    let contentLength = 0;

    try {
      await update.downloadAndInstall((event) => {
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
      }, { restartAfterInstall: true });
      setAppUpdateState("restarting");
    } catch (error) {
      await update.close().catch(() => undefined);
      setAppUpdateError(String(error));
      setAppUpdateState("error");
    }
  }

  function handleAppUpdateClick() {
    if (appUpdateState === "available") {
      if (availableAppUpdate) void installAppUpdate(availableAppUpdate);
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
    closeLauncherOnGameStartRef.current = launcherSettings?.closeLauncherOnGameStart ?? false;
  }, [launcherSettings?.closeLauncherOnGameStart]);

  useEffect(() => {
    if (!message) return;
    const timeout = window.setTimeout(() => setMessage(""), messageType === "error" ? 9000 : 5000);
    return () => window.clearTimeout(timeout);
  }, [message, messageType]);

  useEffect(() => {
    if (!showStartupUpdateScreen || appUpdateState !== "current") return;

    const timeout = window.setTimeout(() => setShowStartupUpdateScreen(false), 900);
    return () => window.clearTimeout(timeout);
  }, [appUpdateState, showStartupUpdateScreen]);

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

    void invoke("ensure_community_server_for_user").catch(() => {
      if (disposed) return;
      setMessage("Não foi possível atualizar o servidor favorito do Project Zomboid.");
      setMessageType("error");
    });

    refreshStatus().catch(() => {
      setMessage("Não foi possível carregar o estado do launcher.");
      setMessageType("error");
    });
    void refreshGameProcesses();
    const gameProcessInterval = window.setInterval(() => void refreshGameProcesses(), 5000);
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
      window.clearInterval(gameProcessInterval);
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

  async function saveModActivationOptions(autoActivatePackageMods: boolean, appendPackageMods: boolean) {
    setSettingsBusy(true);
    try {
      const settings = await invoke<LauncherSettings>("set_mod_activation_options", {
        autoActivatePackageMods,
        appendPackageMods,
      });
      setLauncherSettings(settings);
      setMessage("Preferências de ativação dos mods salvas.");
      setMessageType("success");
    } catch (error) {
      setMessage(String(error));
      setMessageType("error");
    } finally {
      setSettingsBusy(false);
    }
  }

  async function saveAutoSortModLoadOrder(enabled: boolean) {
    setSettingsBusy(true);
    try {
      const settings = await invoke<LauncherSettings>("set_auto_sort_mod_load_order", { enabled });
      setLauncherSettings(settings);
      setMessage("Preferência de ordenação dos mods salva.");
      setMessageType("success");
    } catch (error) {
      setMessage(String(error));
      setMessageType("error");
    } finally {
      setSettingsBusy(false);
    }
  }

  async function saveCloseLauncherOnGameStart(enabled: boolean) {
    setSettingsBusy(true);
    try {
      const settings = await invoke<LauncherSettings>("set_close_launcher_on_game_start", { enabled });
      setLauncherSettings(settings);
      setMessage("Preferência de fechamento do launcher salva.");
      setMessageType("success");
    } catch (error) {
      setMessage(String(error));
      setMessageType("error");
    } finally {
      setSettingsBusy(false);
    }
  }

  async function saveFontSize(fontSize: FontSize) {
    setSettingsBusy(true);
    try {
      const settings = await invoke<LauncherSettings>("set_launcher_font_size", { fontSize });
      setLauncherSettings(settings);
      setMessage("Tamanho da fonte atualizado.");
      setMessageType("success");
    } catch (error) {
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

  async function chooseSteamGameFolder() {
    setSettingsBusy(true);
    try {
      const selected = await open({
        directory: true,
        multiple: false,
        title: t("Escolha a pasta da instalação Steam do Project Zomboid"),
      });
      if (!selected || Array.isArray(selected)) return;
      const settings = await invoke<LauncherSettings>("set_steam_install_dir", {
        steamInstallDir: selected,
      });
      setLauncherSettings(settings);
      setMessage("Pasta da instalação Steam atualizada.");
      setMessageType("success");
    } catch (error) {
      setMessage(String(error));
      setMessageType("error");
    } finally {
      setSettingsBusy(false);
    }
  }

  async function useAutomaticSteamGameFolder() {
    setSettingsBusy(true);
    try {
      const settings = await invoke<LauncherSettings>("set_steam_install_dir", {
        steamInstallDir: null,
      });
      setLauncherSettings(settings);
      setMessage("A detecção automática da instalação Steam foi restaurada.");
      setMessageType("success");
    } catch (error) {
      setMessage(String(error));
      setMessageType("error");
    } finally {
      setSettingsBusy(false);
    }
  }

  async function moveGameInstallation(destinationParent: string): Promise<boolean> {
    if (previewMode) return false;

    setSettingsBusy(true);
    setInstallationAction("moving");
    try {
      const result = await invoke<MoveInstallationResult>("move_game_installation", {
        destinationParent,
      });
      const [nextStatus, nextSettings] = await Promise.all([
        invoke<LauncherStatus>("get_status"),
        invoke<LauncherSettings>("get_launcher_settings"),
      ]);
      setStatus(nextStatus);
      setLauncherSettings(nextSettings);
      setModsPath(nextSettings.modsDir);
      setMessage(result.originalRemoved
        ? "A instalação foi movida com sucesso."
        : "A instalação foi movida, mas a cópia anterior não pôde ser removida.");
      setMessageType(result.originalRemoved ? "success" : "warning");
      return true;
    } catch (error) {
      setMessage(String(error));
      setMessageType("error");
      return false;
    } finally {
      setInstallationAction(null);
      setSettingsBusy(false);
    }
  }

  async function deleteGameInstallation(): Promise<boolean> {
    if (previewMode) return false;

    setSettingsBusy(true);
    setInstallationAction("deleting");
    try {
      await invoke("delete_game_installation");
      const [nextStatus, nextSettings] = await Promise.all([
        invoke<LauncherStatus>("get_status"),
        invoke<LauncherSettings>("get_launcher_settings"),
      ]);
      setStatus(nextStatus);
      setLauncherSettings(nextSettings);
      setModsPath(nextSettings.modsDir);
      setMessage("A instalação do jogo foi excluída.");
      setMessageType("success");
      return true;
    } catch (error) {
      setMessage(String(error));
      setMessageType("error");
      return false;
    } finally {
      setInstallationAction(null);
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
      await refreshMods();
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
      await refreshMods();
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
        title: t("Escolha o arquivo de inicialização do jogo"),
        filters: [{ name: t("Executáveis e scripts do Windows"), extensions: ["exe", "cmd", "bat"] }],
      });
      if (!selected || Array.isArray(selected)) return;

      const settings = await invoke<LauncherSettings>("set_launch_script", {
        launchScript: selected,
      });
      setLauncherSettings(settings);
      setMessage("Arquivo de inicialização atualizado.");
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

  async function saveNoSteamMode(enabled: boolean) {
    setSettingsBusy(true);
    try {
      const settings = await invoke<LauncherSettings>("set_no_steam_mode", { enabled });
      setLauncherSettings(settings);
      setMessage(enabled ? "Modo noSteam ativado." : "Modo noSteam desativado.");
      setMessageType("success");
    } catch (error) {
      setMessage(String(error));
      setMessageType("error");
    } finally {
      setSettingsBusy(false);
    }
  }

  async function saveLaunchViaSteam(enabled: boolean) {
    setSettingsBusy(true);
    try {
      const settings = await invoke<LauncherSettings>("set_launch_via_steam", { enabled });
      setLauncherSettings(settings);
      setMessage("Método de inicialização atualizado.");
      setMessageType("success");
    } catch (error) {
      setMessage(String(error));
      setMessageType("error");
    } finally {
      setSettingsBusy(false);
    }
  }

  async function saveLaunchIntegrationEnabled(
    integration: "pzOptimization" | "zombieBuddy",
    enabled: boolean,
  ) {
    setSettingsBusy(true);
    try {
      const settings = await invoke<LauncherSettings>("set_launch_integration_enabled", {
        integration,
        enabled,
      });
      setLauncherSettings(settings);
      setMessage(integration === "pzOptimization"
        ? "Opção do PZ Optimization atualizada."
        : "Opção do ZombieBuddy atualizada.");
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
      const command = kind === "game" ? "set_game_archive_url" : "set_mods_folder_url";
      const argument = kind === "game" ? "gameArchiveUrl" : "modsFolderUrl";
      const settings = await invoke<LauncherSettings>(command, { [argument]: url });
      setLauncherSettings(settings);
      setMessage(kind === "game" ? "Link do pacote do jogo salvo." : "Link da pasta de mods salvo.");
      setMessageType("success");
      if (kind === "mods") void checkPackageVersion();
    } catch (error) {
      setMessage(String(error));
      setMessageType("error");
    } finally {
      setSettingsBusy(false);
    }
  }

  async function launchInstalledGame(restartSteam = false) {
    const startedAt = Date.now();
    setLaunching(true);
    try {
      await invoke("launch_game", { restartSteam });
      const remaining = 5000 - (Date.now() - startedAt);
      if (remaining > 0) {
        await new Promise<void>((resolve) => window.setTimeout(resolve, remaining));
      }
    } catch (error) {
      if (String(error) === "steamRestartRequired") {
        setShowSteamRestartConfirmation(true);
        return;
      }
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
        if (latestPackage.state === "updateAvailable" || latestPackage.state === "notInstalled") {
          setModsPackagePrompt(latestPackage.state === "notInstalled" ? "install" : "update");
          return;
        }
        await launchInstalledGame();
      } finally {
        setLaunching(false);
      }
      return;
    }

    if (launcherSettings?.launchViaSteam) {
      await launchInstalledGame();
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
      const messageParts: string[] = [];
      if (result.mods.length === 0) {
        messageParts.push(translate(language, "O pacote está vazio. Os mods que já estão instalados foram mantidos."));
      } else {
        messageParts.push(translate(language, `${result.mods.length} mods do pacote foram instalados ou atualizados.`));
      }
      if (result.activeModsUpdated) {
        messageParts.push(translate(language, "Lista ativa atualizada com {count} mods.", { count: result.activeModCount }));
      } else if (result.activeModsError) {
        messageParts.push(translate(language, "Não foi possível ativar os mods automaticamente: {error}", { error: result.activeModsError }));
      }
      if (!result.packageManifestSaved) {
        messageParts.push(translate(language, "Não foi possível atualizar o filtro do pacote."));
      }
      setMessage(messageParts.join(" "));
      setMessageType(!result.packageManifestSaved || Boolean(result.activeModsError) ? "warning" : "success");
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

  async function activateModPreset(presetName: string) {
    setMessage("");
    try {
      const activeModCount = await invoke<number>("activate_mod_preset", { presetName });
      setMessage(translate(language, "Preset “{name}” ativado. {count} mods na lista ativa.", {
        name: presetName,
        count: activeModCount,
      }));
      setMessageType("success");
    } catch (error) {
      setMessage(String(error));
      setMessageType("error");
    }
  }

  function updateModsBeforeLaunch() {
    setModsPackagePrompt(null);
    setPage("mods");
    setMessage("");
    void installMods();
  }

  function launchWithoutUpdatingMods() {
    setModsPackagePrompt(null);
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
        await refreshMods();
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
  const displayedInstallDir = status?.installDir ? displayPath(status.installDir) : null;
  const canLaunchGame = Boolean(status?.installed || launcherSettings?.launchViaSteam);
  const appUpdating = appUpdateState === "checking" || appUpdateState === "installing" || appUpdateState === "restarting";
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
        : appUpdateState === "installing"
          ? t("Baixando atualização...")
          : appUpdateState === "restarting"
            ? t("Reiniciando launcher...")
        : t("Verificando atualizações do launcher no GitHub.");
  const startupUpdateHeading = appUpdateState === "checking"
    ? t("Verificando atualizações")
    : appUpdateState === "current"
      ? t("Seu launcher está atualizado")
      : appUpdateState === "available"
        ? t("Atualização encontrada")
        : appUpdateState === "installing"
          ? appUpdateProgress !== null && appUpdateProgress >= 100
            ? t("Instalando atualização")
            : t("Baixando atualização")
          : appUpdateState === "restarting"
            ? t("Reiniciando launcher")
            : t("Falha ao atualizar o launcher");
  const startupUpdateDescription = appUpdateState === "checking"
    ? t("O launcher verifica atualizações automaticamente antes de abrir.")
    : appUpdateState === "current"
      ? t("A versão mais recente foi confirmada. Abrindo o launcher...")
      : appUpdateState === "available"
        ? appUpdateTitle
        : appUpdateState === "installing"
          ? t("Uma nova versão está sendo baixada e instalada automaticamente.")
          : appUpdateState === "restarting"
            ? t("A atualização foi instalada. O launcher está reiniciando.")
            : t("Não foi possível concluir a atualização. Tente novamente ou continue sem atualizar.");
  const percent = progressPercent(progress);
  const progressTitle = t(progress?.stage === "installing"
    ? "Atualizando a pasta de mods"
    : progress?.stage === "removing"
      ? "Removendo mods selecionados"
    : progress?.stage === "extracting"
      ? operation === "mods" ? "Extraindo mods" : "Preparando os arquivos"
      : operation === "mods" ? "Baixando mods" : "Baixando o pacote");
  const homePackageVersion = packageVersionDisplay(packageVersion, checkingPackageVersion, language);
  const launchStatusLabel = gameIsRunning
    ? "Jogo em execução"
    : gameProcessState === "checking"
      ? "Verificando o jogo..."
      : gameProcessState === "unavailable"
        ? "Não foi possível verificar o jogo"
        : canLaunchGame ? "Pronto para jogar" : "Instale o jogo";
  const launchStateClass = gameProcessState === "running"
    ? "running"
    : gameProcessState === "unavailable"
      ? "unavailable"
      : gameProcessState === "notRunning" && canLaunchGame ? "ready" : "";
  const buttonLabel = gameIsRunning
    ? "Jogo em execução"
    : launching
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
        : canLaunchGame
          ? "Jogar agora"
          : "Instalar jogo";

  if (showStartupUpdateScreen) {
    const updateInProgress = appUpdateState === "checking"
      || appUpdateState === "installing"
      || appUpdateState === "restarting";
    const canContinue = appUpdateState === "error"
      || (appUpdateState === "available" && import.meta.env.DEV);

    return (
      <main className="launcher startup-update-screen" data-font-size={launcherSettings?.fontSize ?? "compact"}>
        <section className="startup-update-panel page-view" aria-labelledby="startup-update-title">
          <div className="startup-update-brand">
            <img src={logoImage} alt="Project Zomboid" />
            <span className="brand-divider" />
            <span className="launcher-label">LAUNCHER</span>
          </div>
          <span className="mods-eyebrow">{t("ATUALIZAÇÃO DO LAUNCHER")}</span>
          <h1 id="startup-update-title">{startupUpdateHeading}</h1>
          <p className="startup-update-description">{startupUpdateDescription}</p>
          {appUpdateState === "error" && appUpdateError && (
            <p className="startup-update-error" role="alert">{t(appUpdateError)}</p>
          )}
          <div className={`startup-update-status ${appUpdateState}`} role="status" aria-live="polite" aria-busy={updateInProgress}>
            {updateInProgress ? (
              <span className="button-spinner startup-update-spinner" aria-hidden="true" />
            ) : appUpdateState === "current" ? (
              <CircleCheck aria-hidden="true" />
            ) : appUpdateState === "error" ? (
              <CircleAlert aria-hidden="true" />
            ) : (
              <DownloadIcon />
            )}
            <span>{appUpdateLabel}</span>
          </div>
          {appUpdateState === "installing" && (
            <div
              className={`progress-track startup-update-progress${appUpdateProgress === null ? " indeterminate" : ""}`}
              role="progressbar"
              aria-label={t("Progresso da atualização")}
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={appUpdateProgress ?? undefined}
            >
              <span style={{ transform: appUpdateProgress === null ? undefined : `scaleX(${appUpdateProgress / 100})` }} />
            </div>
          )}
          {canContinue && (
            <div className="startup-update-actions">
              {appUpdateState === "error" && (
                <button className="folder-button" type="button" onClick={handleAppUpdateClick}>
                  <RefreshIcon />
                  {t("Tentar novamente")}
                </button>
              )}
              <button
                className="primary-button"
                type="button"
                onClick={() => setShowStartupUpdateScreen(false)}
              >
                <span>{t(appUpdateState === "error" ? "Continuar sem atualizar" : "Continuar para o launcher")}</span>
                <ArrowRight aria-hidden="true" />
              </button>
            </div>
          )}
        </section>
      </main>
    );
  }

  return (
    <main className={"launcher " + (previewMode ? "preview-mode" : "")} data-font-size={launcherSettings?.fontSize ?? "compact"}>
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
            disabled={appUpdating || busy || launching || (appUpdateState === "available" && import.meta.env.DEV)}
            aria-busy={appUpdateState === "checking" || appUpdating}
            title={appUpdateTitle}
          >
            {appUpdateState === "checking" || appUpdating ? (
              <span className="button-spinner small" aria-hidden="true" />
            ) : appUpdateState === "available" ? (
              <DownloadIcon />
            ) : appUpdateState === "current" ? (
              <CircleCheck aria-hidden="true" />
            ) : (
              <RefreshIcon />
            )}
            <span aria-live="polite">{appUpdateLabel}</span>
          </button>
        </div>
      </header>

      {message && (
        <div
          className={`message toast-notification ${messageType}`}
          role={messageType === "error" ? "alert" : "status"}
          aria-live={messageType === "error" ? "assertive" : "polite"}
          aria-atomic="true"
        >
          <span className="message-mark" aria-hidden="true">
            {messageType === "success" ? <CircleCheck /> : messageType === "warning" ? <TriangleAlert /> : <CircleX />}
          </span>
          <span>{t(message)}</span>
          <button type="button" onClick={() => setMessage("")} aria-label={t("Fechar")} title={t("Fechar")}>
            <CloseIcon />
          </button>
        </div>
      )}

      <section className={"content " + (page === "mods" ? "mods-content" : page === "settings" ? "settings-content" : "")}>
        <img className="scene-backdrop" src={heroImage} alt="" aria-hidden="true" />
        {page === "mods" ? (
          <ModsLibrary
            language={language}
            gameRunning={gameIsRunning}
            modsPath={modsPath}
            foldersDisabled={busy || launching || appUpdating || previewMode}
            onOpenModsFolder={() => void openFolderInExplorer("mods")}
            snapshot={modsLibrary}
            loading={modsLoading}
            busy={busy}
            appUpdating={appUpdating}
            operation={operation}
            progress={progress}
            progressTitle={progressTitle}
            percent={percent}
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
            onActivatePreset={activateModPreset}
            onCancel={() => void cancel()}
            onRemove={removeMods}
          />
        ) : page === "settings" ? (
          <SettingsPage
            language={language}
            gameRunning={gameIsRunning}
            onLanguageChange={saveLanguage}
            onFontSizeChange={saveFontSize}
            onSaveModActivationOptions={saveModActivationOptions}
            onSaveAutoSortModLoadOrder={saveAutoSortModLoadOrder}
            onSaveCloseLauncherOnGameStart={saveCloseLauncherOnGameStart}
            installDir={displayedInstallDir}
            installationInstalled={status?.installed ?? false}
            installationAction={installationAction}
            settings={launcherSettings}
            disabled={busy || launching || appUpdating || settingsBusy || previewMode}
            onClearMessage={() => setMessage("")}
            onChooseGameFolder={chooseFolder}
            onChooseSteamGameFolder={chooseSteamGameFolder}
            onUseAutomaticSteamGameFolder={useAutomaticSteamGameFolder}
            onMoveGameInstallation={moveGameInstallation}
            onDeleteGameInstallation={deleteGameInstallation}
            onChooseModsFolder={chooseModsFolder}
            onUseDefaultModsFolder={useDefaultModsFolder}
            onChooseLaunchScript={chooseLaunchScript}
            onUseDefaultLaunchScript={useDefaultLaunchScript}
            onSaveGameArchiveUrl={(url) => saveArchiveSource("game", url)}
            onResetGameArchiveUrl={() => saveArchiveSource("game", null)}
            onSaveModsFolderUrl={(url) => saveArchiveSource("mods", url)}
            onResetModsFolderUrl={() => saveArchiveSource("mods", null)}
          />
        ) : (
        <section
          className="launch-panel page-view"
          aria-label={t("Project Zomboid")}
        >
          <div className="launch-status">
            <span className={`state-dot ${launchStateClass}`} />
            <h1 className="panel-title">{t(launchStatusLabel)}</h1>
          </div>
          <div className="folder-row">
            <div className="folder-icon" aria-hidden="true">
              <FolderIcon />
            </div>
            <div className="folder-copy">
              <span>{t("Pasta do jogo")}</span>
              <strong title={displayedInstallDir ?? undefined}>{displayedInstallDir ?? t("Carregando...")}</strong>
            </div>
            <button
              className="folder-button folder-open-button"
              type="button"
              onClick={() => void openFolderInExplorer("game")}
              disabled={!status?.installDir || busy || launching || appUpdating || previewMode}
              aria-label={t("Abrir pasta do jogo")}
              title={t("Abrir pasta do jogo")}
            >
              <OpenFolderIcon />
              {t("Abrir pasta")}
            </button>
          </div>

          <div
            className={`package-version-status home-package-version ${homePackageVersion.tone}`}
            role="status"
            aria-live="polite"
          >
            <span className="package-version-mark" aria-hidden="true">
              {checkingPackageVersion ? <span className="button-spinner small" /> : <PackageVersionIcon state={packageVersion.state} />}
            </span>
            <span className="package-version-copy">
              <strong>{homePackageVersion.title}</strong>
              <small>{homePackageVersion.description}</small>
              <small className="home-mods-caution">
                {t(gameIsRunning ? "Feche ou encerre o jogo antes de atualizar os mods." : "Feche o jogo antes de atualizar.")}
              </small>
            </span>
            <button
              className="home-mods-update-button"
              type="button"
              onClick={() => void installMods()}
              disabled={!modsPath || checkingPackageVersion || busy || appUpdating || gameIsRunning || previewMode}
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
                className={`progress-track${progress.total <= 0 ? " indeterminate" : ""}`}
                role="progressbar"
                aria-valuenow={percent}
                aria-valuemin={0}
                aria-valuemax={100}
                aria-valuetext={progress.total > 0 ? `${percent}%` : t("Calculando tamanho")}
                aria-label={progressTitle}
              >
                <span style={{ transform: progress.total > 0 ? `scaleX(${percent / 100})` : undefined }} />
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

          <div className="actions">
            <button
              className={`primary-button ${gameIsRunning ? "game-running-button" : ""}`}
              type="button"
              onClick={start}
              disabled={!status || busy || launching || checkingPackageVersion || appUpdating || gameIsRunning || forceStoppingGame || settingsBusy || previewMode}
              aria-busy={busy || launching || checkingPackageVersion || appUpdating}
            >
              <span aria-live="polite">{t(buttonLabel)}</span>
              {launching || operation === "mods" || (checkingPackageVersion && page === "game" && status?.installed) ? (
                <span className="button-spinner" aria-hidden="true" />
              ) : (
                canLaunchGame ? gameIsRunning ? <Pause aria-hidden="true" /> : <Play aria-hidden="true" /> : <DownloadIcon aria-hidden="true" />
              )}
            </button>
            {page === "game" && (
              <details
                ref={launchModeControlRef}
                className="launch-mode-control"
                onToggle={(event) => {
                  const control = event.currentTarget;
                  if (!control.open) {
                    setLaunchPopoverOpen(false);
                    setLaunchPopoverStyle(undefined);
                    return;
                  }
                  setLaunchPopoverOpen(true);
                  setLaunchPopoverStyle({ visibility: "hidden" });
                  requestAnimationFrame(() => positionLaunchPopover(control));
                }}
              >
                <summary
                  className="launch-mode-button"
                  aria-label={t("Configurações de inicialização")}
                  title={t("Configurações de inicialização")}
                >
                  <Settings size={20} strokeWidth={1.8} aria-hidden="true" />
                </summary>
                {launchPopoverOpen && createPortal(
                  <div
                    ref={launchPopoverRef}
                    className="launch-mode-popover"
                    data-font-size={launcherSettings?.fontSize ?? "compact"}
                    style={launchPopoverStyle}
                    onKeyDown={(event) => {
                      if (event.key === "Escape" && launchModeControlRef.current) {
                        launchModeControlRef.current.open = false;
                        setLaunchPopoverOpen(false);
                        setLaunchPopoverStyle(undefined);
                      }
                    }}
                  >
                  <strong>{t("Iniciar por")}</strong>
                  <div className="launch-mode-options" role="radiogroup" aria-label={t("Iniciar por")}>
                    <label className="launch-mode-option">
                      <input
                        type="radio"
                        name="launch-source"
                        checked={!(launcherSettings?.launchViaSteam ?? false)}
                        onChange={() => void saveLaunchViaSteam(false)}
                        disabled={settingsBusy || busy || launching || appUpdating || gameIsRunning || previewMode}
                      />
                      <span>
                        <b>{t("Arquivo local")}</b>
                        <small>{t("Executar o arquivo de inicialização selecionado.")}</small>
                      </span>
                    </label>
                    <label className="launch-mode-option">
                      <input
                        type="radio"
                        name="launch-source"
                        checked={launcherSettings?.launchViaSteam ?? false}
                        onChange={() => void saveLaunchViaSteam(true)}
                        disabled={settingsBusy || busy || launching || appUpdating || gameIsRunning || previewMode}
                      />
                      <span>
                        <b>{t("Steam")}</b>
                        <small>{t("Iniciar pela Steam e usar as opções salvas nas propriedades do jogo.")}</small>
                      </span>
                    </label>
                  </div>
                  <label className="launch-mode-option launch-mode-no-steam-option">
                    <input
                      type="checkbox"
                      checked={launcherSettings?.noSteamMode ?? true}
                      onChange={(event) => void saveNoSteamMode(event.target.checked)}
                      disabled={settingsBusy || busy || launching || appUpdating || gameIsRunning || previewMode}
                    />
                    <span>
                      <b>{t("Modo noSteam")}</b>
                      <small>{t("Ativar o modo noSteam, independentemente de iniciar pelo arquivo local ou pela Steam.")}</small>
                    </span>
                  </label>
                  <label className="launch-mode-option launch-mode-integration-option">
                    <input
                      type="checkbox"
                      checked={launcherSettings?.pzOptimizationEnabled ?? false}
                      onChange={(event) => void saveLaunchIntegrationEnabled("pzOptimization", event.target.checked)}
                      disabled={
                        settingsBusy ||
                        busy ||
                        launching ||
                        appUpdating ||
                        gameIsRunning ||
                        previewMode ||
                        !launcherSettings?.pzOptimizationDetected
                      }
                    />
                    <span>
                      <b>{t("PZ Optimization")}</b>
                      <small>
                        {launcherSettings?.pzOptimizationDetected
                          ? t("Detected. Adds the PZOpt launcher to Steam launch options.")
                          : t("No PZ Optimization files were detected in the selected game folder.")}
                      </small>
                    </span>
                  </label>
                  <label className="launch-mode-option">
                    <input
                      type="checkbox"
                      checked={launcherSettings?.zombieBuddyEnabled ?? false}
                      onChange={(event) => void saveLaunchIntegrationEnabled("zombieBuddy", event.target.checked)}
                      disabled={
                        settingsBusy ||
                        busy ||
                        launching ||
                        appUpdating ||
                        gameIsRunning ||
                        previewMode ||
                        !launcherSettings?.zombieBuddyDetected
                      }
                    />
                    <span>
                      <b>{t("ZombieBuddy")}</b>
                      <small>
                        {launcherSettings?.zombieBuddyDetected
                          ? t("Detected. Adds the ZombieBuddy agent to Steam launch options.")
                          : t("No ZombieBuddy files were detected in the selected game folder.")}
                      </small>
                    </span>
                  </label>
                  <small className="launch-mode-integration-note">
                    {t("A Steam será reiniciada com sua confirmação quando as opções de inicialização precisarem mudar.")}
                  </small>
                  </div>,
                  document.body,
                )}
              </details>
            )}
            {gameIsRunning && (
              <button
                className="force-stop-button"
                type="button"
                onClick={() => {
                  setMessage("");
                  setShowForceStopConfirmation(true);
                }}
                disabled={forceStoppingGame || appUpdating || previewMode}
              >
                {t("Encerrar à força")}
              </button>
            )}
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

          {!status?.installed && !launcherSettings?.launchViaSteam && !busy && (
            <p className="storage-note">{t("O espaço livre é verificado antes da instalação.")}</p>
          )}
        </section>
        )}
      </section>
      {modsPackagePrompt && (
        <div className="modal-backdrop">
          <section
            className="outdated-package-modal"
            role="dialog"
            aria-modal="true"
            aria-labelledby="outdated-package-title"
          >
            <span className="mods-eyebrow">{t(modsPackagePrompt === "install" ? "MODS RECOMENDADOS" : "ATUALIZAÇÃO RECOMENDADA")}</span>
            <h2 id="outdated-package-title">
              {t(modsPackagePrompt === "install" ? "Instalar os mods antes de jogar?" : "Há uma versão nova dos mods")}
            </h2>
            <p>
              {t(modsPackagePrompt === "install"
                ? "O pacote de mods ainda não foi instalado. Recomendamos instalá-lo antes de jogar."
                : "O pacote instalado está desatualizado. Recomendamos atualizar os mods antes de jogar para evitar problemas de compatibilidade.")}
            </p>
            <div className="modal-actions">
              <button className="folder-button" type="button" onClick={() => setModsPackagePrompt(null)}>
                {t("Voltar")}
              </button>
              <button className="folder-button play-outdated-button" type="button" onClick={launchWithoutUpdatingMods}>
                {t(modsPackagePrompt === "install" ? "Jogar sem instalar" : "Jogar assim mesmo")}
              </button>
              <button className="primary-button update-before-play-button" type="button" onClick={updateModsBeforeLaunch}>
                {t(modsPackagePrompt === "install" ? "Instalar mods" : "Atualizar mods")}
                <DownloadIcon />
              </button>
            </div>
          </section>
        </div>
      )}
      {showSteamRestartConfirmation && (
        <div className="modal-backdrop">
          <section className="outdated-package-modal" role="dialog" aria-modal="true" aria-labelledby="steam-restart-title">
            <h2 id="steam-restart-title">{t("Reiniciar a Steam para aplicar as opções?")}</h2>
            <p>{t("A Steam precisa reiniciar para usar as opções selecionadas. O launcher fechará a Steam normalmente, salvará as opções e abrirá o jogo. Finalize outros jogos e aguarde os downloads antes de continuar.")}</p>
            <div className="modal-actions">
              <button className="folder-button" type="button" onClick={() => setShowSteamRestartConfirmation(false)}>
                {t("Cancelar")}
              </button>
              <button className="primary-button update-before-play-button" type="button" onClick={() => {
                setShowSteamRestartConfirmation(false);
                void launchInstalledGame(true);
              }}>
                {t("Reiniciar Steam e jogar")}
              </button>
            </div>
          </section>
        </div>
      )}
      {showForceStopConfirmation && (
        <div className="modal-backdrop">
          <section
            className="force-stop-modal"
            role="dialog"
            aria-modal="true"
            aria-labelledby="force-stop-title"
          >
            <span className="mods-eyebrow">{t("ENCERRAMENTO FORÇADO")}</span>
            <h2 id="force-stop-title">{t("Encerrar o Project Zomboid?")}</h2>
            <p>{t("O jogo será encerrado imediatamente. O progresso não salvo pode ser perdido.")}</p>
            <div className="modal-actions">
              <button
                className="folder-button"
                type="button"
                onClick={() => setShowForceStopConfirmation(false)}
                disabled={forceStoppingGame}
              >
                {t("Cancelar")}
              </button>
              <button
                className="force-stop-confirm-button"
                type="button"
                onClick={() => void forceStopGame()}
                disabled={forceStoppingGame}
                aria-busy={forceStoppingGame}
              >
                {forceStoppingGame ? <span className="button-spinner small" aria-hidden="true" /> : null}
                {t(forceStoppingGame ? "Encerrando o jogo..." : "Forçar encerramento")}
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
  gameRunning: boolean;
  onLanguageChange: (language: Language) => void;
  onFontSizeChange: (fontSize: FontSize) => Promise<void>;
  onSaveModActivationOptions: (autoActivatePackageMods: boolean, appendPackageMods: boolean) => Promise<void>;
  onSaveAutoSortModLoadOrder: (enabled: boolean) => Promise<void>;
  onSaveCloseLauncherOnGameStart: (enabled: boolean) => Promise<void>;
  installDir: string | null;
  installationInstalled: boolean;
  installationAction: InstallationAction;
  settings: LauncherSettings | null;
  disabled: boolean;
  onClearMessage: () => void;
  onChooseGameFolder: () => void;
  onChooseSteamGameFolder: () => void;
  onUseAutomaticSteamGameFolder: () => void;
  onMoveGameInstallation: (destinationParent: string) => Promise<boolean>;
  onDeleteGameInstallation: () => Promise<boolean>;
  onChooseModsFolder: () => void;
  onUseDefaultModsFolder: () => void;
  onChooseLaunchScript: () => void;
  onUseDefaultLaunchScript: () => void;
  onSaveGameArchiveUrl: (url: string) => Promise<void>;
  onResetGameArchiveUrl: () => Promise<void>;
  onSaveModsFolderUrl: (url: string) => Promise<void>;
  onResetModsFolderUrl: () => Promise<void>;
};

function SettingsPage({
  language,
  gameRunning,
  onLanguageChange,
  onFontSizeChange,
  onSaveModActivationOptions,
  onSaveAutoSortModLoadOrder,
  onSaveCloseLauncherOnGameStart,
  installDir,
  installationInstalled,
  installationAction,
  settings,
  disabled,
  onClearMessage,
  onChooseGameFolder,
  onChooseSteamGameFolder,
  onUseAutomaticSteamGameFolder,
  onMoveGameInstallation,
  onDeleteGameInstallation,
  onChooseModsFolder,
  onUseDefaultModsFolder,
  onChooseLaunchScript,
  onUseDefaultLaunchScript,
  onSaveGameArchiveUrl,
  onResetGameArchiveUrl,
  onSaveModsFolderUrl,
  onResetModsFolderUrl,
}: SettingsPageProps) {
  const t = (source: string, values?: TranslationValues) => translate(language, source, values);
  const controlsDisabled = disabled || !settings;
  const [gameArchiveUrl, setGameArchiveUrl] = useState(settings?.gameArchiveUrl ?? "");
  const [modsFolderUrl, setModsFolderUrl] = useState(settings?.modsFolderUrl ?? "");
  const [pendingMoveParent, setPendingMoveParent] = useState<string | null>(null);
  const [pendingDelete, setPendingDelete] = useState(false);
  const [destinationDialogError, setDestinationDialogError] = useState("");
  const installationFolderName = installDir ? pathFolderName(installDir) : "";
  const moveDestination = pendingMoveParent && installationFolderName
    ? joinFolderPath(pendingMoveParent, installationFolderName)
    : "";

  useEffect(() => {
    setGameArchiveUrl(settings?.gameArchiveUrl ?? "");
  }, [settings?.gameArchiveUrl]);

  useEffect(() => {
    setModsFolderUrl(settings?.modsFolderUrl ?? "");
  }, [settings?.modsFolderUrl]);

  async function chooseInstallationMoveDestination() {
    setDestinationDialogError("");
    onClearMessage();
    try {
      const selected = await open({
        directory: true,
        multiple: false,
        title: t("Escolha a pasta onde a instalação será movida"),
      });
      if (selected && !Array.isArray(selected)) setPendingMoveParent(selected);
    } catch (error) {
      setDestinationDialogError(String(error));
    }
  }

  async function confirmMoveInstallation() {
    if (!pendingMoveParent) return;
    if (await onMoveGameInstallation(pendingMoveParent)) setPendingMoveParent(null);
  }

  async function confirmDeleteInstallation() {
    if (await onDeleteGameInstallation()) setPendingDelete(false);
  }

  return (
    <>
    <section className="settings-panel page-view" aria-labelledby="settings-title">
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

      <div className="settings-source font-size-setting">
        <div className="settings-source-heading">
          <div>
            <h2>{t("Tamanho da fonte")}</h2>
            <p>{t("Ajuste o tamanho dos textos em toda a interface do launcher.")}</p>
          </div>
        </div>
        <label className="settings-source-field">
          <span>{t("Tamanho do texto")}</span>
          <select
            value={settings?.fontSize ?? "compact"}
            onChange={(event) => void onFontSizeChange(event.target.value as FontSize)}
            disabled={controlsDisabled}
            aria-label={t("Tamanho da fonte")}
          >
            <option value="compact">{t("Compacto")}</option>
            <option value="standard">{t("Padrão (+6%)")}</option>
            <option value="large">{t("Maior (+14%)")}</option>
          </select>
        </label>
      </div>

      <div className="settings-row">
        <span className="settings-icon" aria-hidden="true"><HardDrive /></span>
        <div className="settings-copy">
          <div className="settings-title-row">
            <h2>{t("Instalação local")}</h2>
            <span className="settings-badge">{t("Arquivo local")}</span>
          </div>
          <p>{t("Usada para iniciar pelo arquivo local e como destino do pacote do jogo.")}</p>
          {gameRunning && <p>{t("A pasta do jogo não pode ser alterada enquanto ele estiver aberto.")}</p>}
          <strong title={installDir ?? undefined}>{installDir ?? t("Carregando pasta do jogo…")}</strong>
        </div>
        <button className="folder-button settings-action" type="button" onClick={onChooseGameFolder} disabled={controlsDisabled || gameRunning}>
          {t("Alterar pasta")}
        </button>
      </div>

      <div className="settings-row">
        <span className="settings-icon" aria-hidden="true"><OpenFolderIcon /></span>
        <div className="settings-copy">
          <div className="settings-title-row">
            <h2>{t("Instalação Steam")}</h2>
            <span className="settings-badge">
              {t(settings?.customSteamInstallDir ? "Pasta personalizada" : "Detecção automática")}
            </span>
          </div>
          <p>{t("Usada ao iniciar pela Steam. Se a detecção falhar, selecione a pasta que contém ProjectZomboid64.exe.")}</p>
          <strong title={settings?.steamInstallDir ? displayPath(settings.steamInstallDir) : undefined}>
            {settings?.steamInstallDir
              ? displayPath(settings.steamInstallDir)
              : t("Instalação Steam não encontrada. Escolha a pasta do jogo.")}
          </strong>
        </div>
        <div className="settings-actions">
          <button className="folder-button settings-action" type="button" onClick={onChooseSteamGameFolder} disabled={controlsDisabled || gameRunning}>
            {t("Escolher pasta")}
          </button>
          {settings?.customSteamInstallDir && (
            <button className="settings-reset" type="button" onClick={onUseAutomaticSteamGameFolder} disabled={controlsDisabled || gameRunning}>
              {t("Detectar automaticamente")}
            </button>
          )}
        </div>
      </div>

      <div className="settings-row installation-management-row">
        <span className="settings-icon" aria-hidden="true"><FolderCog /></span>
        <div className="settings-copy">
          <div className="settings-title-row"><h2>{t("Gerenciar instalação")}</h2></div>
          <p>{t("Mova a instalação para outra pasta ou exclua os arquivos do jogo.")}</p>
          {!installationInstalled && <p>{t("Uma instalação válida é necessária para mover ou excluir os arquivos.")}</p>}
        </div>
        <div className="settings-actions installation-management-actions">
          <button
            className="folder-button settings-action"
            type="button"
            onClick={() => void chooseInstallationMoveDestination()}
            disabled={controlsDisabled || gameRunning || !installationInstalled}
          >
            {t("Mover instalação")}
          </button>
          <button
            className="folder-button settings-action installation-delete-action"
            type="button"
            onClick={() => {
              onClearMessage();
              setPendingDelete(true);
            }}
            disabled={controlsDisabled || gameRunning || !installationInstalled}
          >
            {t("Excluir instalação")}
          </button>
        </div>
      </div>
      {destinationDialogError && <div className="message error" role="alert">{t(destinationDialogError)}</div>}

      <div className="settings-row">
        <span className="settings-icon" aria-hidden="true"><Package /></span>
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
            <span className="settings-badge">{t(settings?.customLaunchScript ? "Arquivo personalizado" : "Padrão do jogo")}</span>
          </div>
          <p>{t("Escolha um arquivo .exe, .cmd ou .bat. Ele será executado a partir da própria pasta.")}</p>
          <strong title={settings?.launchScript ? displayPath(settings.launchScript) : undefined}>
            {settings?.launchScript ? displayPath(settings.launchScript) : t("Carregando configurações…")}
          </strong>
        </div>
        <div className="settings-actions">
          <button className="folder-button settings-action" type="button" onClick={onChooseLaunchScript} disabled={controlsDisabled}>
            {t("Escolher arquivo")}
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
            <h2>{t("Fechamento do launcher")}</h2>
            <p>{t("O launcher pode fechar sozinho quando detectar que o Project Zomboid iniciou.")}</p>
          </div>
        </div>
        <label className="settings-checkbox-row">
          <input
            type="checkbox"
            checked={settings?.closeLauncherOnGameStart ?? false}
            onChange={(event) => void onSaveCloseLauncherOnGameStart(event.target.checked)}
            disabled={controlsDisabled}
          />
          <span>
            <strong>{t("Fechar o launcher quando o jogo iniciar")}</strong>
            <small>{t("A opção fica desativada por padrão. Um jogo que já estava aberto ao iniciar o launcher não acionará o fechamento.")}</small>
          </span>
        </label>
      </div>

      <div className="settings-source">
        <div className="settings-source-heading">
          <div>
            <h2>{t("Ativação automática do pacote")}</h2>
            <p>{t("Escolha se o launcher ativa os mods logo após instalar o pacote.")}</p>
          </div>
        </div>
        <label className="settings-checkbox-row">
          <input
            type="checkbox"
            checked={settings?.autoActivatePackageMods ?? true}
            onChange={(event) => void onSaveModActivationOptions(
              event.target.checked,
              settings?.appendPackageMods ?? false,
            )}
            disabled={controlsDisabled}
          />
          <span>
            <strong>{t("Ativar os mods do pacote automaticamente")}</strong>
            <small>{t("Após instalar, a lista ativa do jogo será substituída pelos mods deste pacote.")}</small>
          </span>
        </label>
        <label className={`settings-checkbox-row nested${settings?.autoActivatePackageMods ? "" : " disabled"}`}>
          <input
            type="checkbox"
            checked={settings?.appendPackageMods ?? false}
            onChange={(event) => void onSaveModActivationOptions(
              settings?.autoActivatePackageMods ?? true,
              event.target.checked,
            )}
            disabled={controlsDisabled || !settings?.autoActivatePackageMods}
          />
          <span>
            <strong>{t("Acrescentar sem desativar os outros")}</strong>
            <small>{t("Manter mods já ativos e acrescentar os mods do pacote.")}</small>
          </span>
        </label>
      </div>

      <div className="settings-source">
        <div className="settings-source-heading">
          <div>
            <h2>{t("Ordem de carregamento dos mods")}</h2>
            <p>{t("Use as regras de ordenação do Mod Load Order Sorter para a lista ativa do cliente.")}</p>
          </div>
        </div>
        <label className="settings-checkbox-row">
          <input
            type="checkbox"
            checked={settings?.autoSortModLoadOrder ?? true}
            onChange={(event) => void onSaveAutoSortModLoadOrder(event.target.checked)}
            disabled={controlsDisabled}
          />
          <span>
            <strong>{t("Ordenar mods automaticamente")}</strong>
            <small>{t("A ordem é aplicada ao ativar mods e antes de iniciar o jogo. Desative para manter a ordem manual.")}</small>
          </span>
        </label>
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
            <h2>{t("Pasta de distribuição de mods")}</h2>
            <p>{t("Pasta pública do Google Drive que contém o manifesto e um ZIP para cada mod.")}</p>
          </div>
          <span className="settings-badge">{t(settings?.customModsFolderUrl ? "Personalizado" : "Padrão")}</span>
        </div>
        <form className="settings-source-control" onSubmit={(event) => {
          event.preventDefault();
          void onSaveModsFolderUrl(modsFolderUrl);
        }}>
          <label className="settings-source-field">
            <span>{t("Link da pasta do Google Drive")}</span>
            <input
              type="url"
              required
              value={modsFolderUrl}
              onChange={(event) => setModsFolderUrl(event.target.value)}
              disabled={controlsDisabled}
              aria-label={t("Link da pasta pública do Google Drive para os mods")}
              spellCheck={false}
            />
          </label>
          <div className="settings-source-actions">
            <button className="folder-button" type="submit" disabled={controlsDisabled || !modsFolderUrl.trim()}>
              {t("Salvar link")}
            </button>
            {settings?.customModsFolderUrl && (
              <button className="settings-reset" type="button" onClick={() => void onResetModsFolderUrl()} disabled={controlsDisabled}>
                {t("Restaurar padrão")}
              </button>
            )}
          </div>
        </form>
      </div>

      <p className="settings-note">{t("Alterar uma pasta não move os arquivos que já estão no local anterior.")}</p>
      <p className="settings-note">{t("Os links precisam apontar para itens públicos do Google Drive compartilhados com acesso para os usuários do launcher.")}</p>

    </section>
    {pendingMoveParent && moveDestination && (
      <div className="modal-backdrop">
        <section className="installation-action-modal" role="dialog" aria-modal="true" aria-labelledby="move-installation-title">
          <span className="mods-eyebrow">{t("MOVER INSTALAÇÃO")}</span>
          <h2 id="move-installation-title">{t("Mover a instalação atual?")}</h2>
          <p>{t("A instalação será movida para a pasta abaixo. Se estiver em outra unidade, o launcher copia os arquivos e confere os arquivos essenciais antes de remover a origem.")}</p>
          <div className="installation-destination">
            <span>{t("Novo local")}</span>
            <strong>{moveDestination}</strong>
          </div>
          <div className="modal-actions">
            <button className="folder-button" type="button" onClick={() => setPendingMoveParent(null)} disabled={installationAction !== null}>
              {t("Cancelar")}
            </button>
            <button
              className="primary-button installation-confirm-button"
              type="button"
              onClick={() => void confirmMoveInstallation()}
              disabled={installationAction !== null || controlsDisabled || gameRunning}
              aria-busy={installationAction === "moving"}
            >
              {installationAction === "moving" && <span className="button-spinner small" aria-hidden="true" />}
              {t(installationAction === "moving" ? "Movendo instalação…" : "Mover instalação")}
            </button>
          </div>
        </section>
      </div>
    )}
    {pendingDelete && (
      <div className="modal-backdrop">
        <section className="installation-action-modal installation-delete-modal" role="dialog" aria-modal="true" aria-labelledby="delete-installation-title">
          <span className="mods-eyebrow">{t("EXCLUSÃO PERMANENTE")}</span>
          <h2 id="delete-installation-title">{t("Excluir a instalação atual?")}</h2>
          <p>{t("Todos os arquivos desta pasta serão excluídos permanentemente. Arquivos fora dela, como saves e mods armazenados no perfil do usuário, não serão removidos.")}</p>
          {installDir && <div className="installation-destination"><span>{t("Pasta a excluir")}</span><strong>{installDir}</strong></div>}
          <div className="modal-actions">
            <button className="folder-button" type="button" onClick={() => setPendingDelete(false)} disabled={installationAction !== null}>
              {t("Cancelar")}
            </button>
            <button
              className="installation-delete-confirm"
              type="button"
              onClick={() => void confirmDeleteInstallation()}
              disabled={installationAction !== null || controlsDisabled || gameRunning}
              aria-busy={installationAction === "deleting"}
            >
              {installationAction === "deleting" && <span className="button-spinner small" aria-hidden="true" />}
              {t(installationAction === "deleting" ? "Excluindo instalação…" : "Excluir instalação")}
            </button>
          </div>
        </section>
      </div>
    )}
    </>
  );
}

type ModsLibraryProps = {
  language: Language;
  gameRunning: boolean;
  modsPath: string | null;
  foldersDisabled: boolean;
  onOpenModsFolder: () => void;
  snapshot: InstalledModsSnapshot | null;
  loading: boolean;
  busy: boolean;
  appUpdating: boolean;
  operation: Operation;
  progress: InstallProgress | null;
  progressTitle: string;
  percent: number;
  cancelling: boolean;
  previewMode: boolean;
  packageVersion: ModPackageUpdateStatus;
  checkingPackageVersion: boolean;
  onRefresh: () => void;
  onCheckPackageVersion: () => void;
  onInstall: () => void;
  onActivatePreset: (presetName: string) => Promise<void>;
  onCancel: () => void;
  onRemove: (folderNames: string[]) => Promise<RemoveModsResult>;
};

function ModsLibrary({
  language,
  gameRunning,
  modsPath,
  foldersDisabled,
  onOpenModsFolder,
  snapshot,
  loading,
  busy,
  appUpdating,
  operation,
  progress,
  progressTitle,
  percent,
  cancelling,
  previewMode,
  packageVersion,
  checkingPackageVersion,
  onRefresh,
  onCheckPackageVersion,
  onInstall,
  onActivatePreset,
  onCancel,
  onRemove,
}: ModsLibraryProps) {
  const t = (source: string, values?: TranslationValues) => translate(language, source, values);
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<ModFilter>("all");
  const [selectedPresetName, setSelectedPresetName] = useState("");
  const [activatingPreset, setActivatingPreset] = useState(false);
  const [selectedFolders, setSelectedFolders] = useState<string[]>([]);
  const [pendingRemoval, setPendingRemoval] = useState<InstalledMod[] | null>(null);
  const visibleSelectionRef = useRef<HTMLInputElement>(null);
  const mods = snapshot?.mods ?? [];
  const presets = snapshot?.presets ?? [];
  const selectedPreset = presets.find((preset) => preset.name === selectedPresetName) ?? null;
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

  async function activateSelectedPreset() {
    if (!selectedPreset || activatingPreset) return;
    setActivatingPreset(true);
    try {
      await onActivatePreset(selectedPreset.name);
    } finally {
      setActivatingPreset(false);
    }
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
    <section className="mods-library page-view" aria-label={t("Biblioteca de mods instalados")}>
      <div className="mods-heading">
        <div>
          <h1>{t("Mods instalados")}</h1>
          <span className="mods-count">
            {loading
              ? t("Lendo a pasta de mods…")
              : t(mods.length === 1 ? "{count} mod instalado" : "{count} mods instalados", { count: mods.length })}
          </span>
        </div>
        <div className="mods-heading-tools">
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
        <button
          className="folder-button folder-open-button"
          type="button"
          onClick={onOpenModsFolder}
          disabled={!modsPath || foldersDisabled}
          aria-label={t("Abrir pasta de mods")}
          title={t("Abrir pasta de mods")}
        >
          <OpenFolderIcon />
          {t("Abrir pasta")}
        </button>
      </div>

      <div className="mods-workspace">
        <div className="mods-main-column">
          <div className="installed-mod-list" aria-live="polite">
            {filteredMods.length > 0 && (
              <div className="installed-mod-head">
                <label className="installed-mod-select-all">
                  <input
                    ref={visibleSelectionRef}
                    type="checkbox"
                    checked={allVisibleSelected}
                    onChange={toggleVisibleSelection}
                    disabled={busy || appUpdating || previewMode || filteredMods.length === 0}
                    aria-label={t("Selecionar todos os mods visíveis")}
                    title={t("Selecionar todos os mods visíveis")}
                  />
                  <span>{t("Selecionar todos os mods visíveis")}</span>
                </label>
                <span>{t(filteredMods.length === 1 ? "{count} resultado" : "{count} resultados", { count: filteredMods.length })}</span>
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
                  <span className="installed-mod-meta">
                    <span className="build-list">
                      {mod.supportedBuilds.length ? mod.supportedBuilds.map((build) => `B${build}`).join(" · ") : t("Não indicado")}
                    </span>
                    <span className={`package-badge ${snapshot?.packageKnown ? mod.inLastPackage ? "in-package" : "outside-package" : "unknown-package"}`}>
                      {snapshot?.packageKnown ? mod.inLastPackage ? t("No pacote") : t("Fora do pacote") : t("Sem sincronização")}
                    </span>
                  </span>
                </span>
              </label>
            ))}
          </div>

        </div>

        <aside className="mods-side-column" aria-label={t("Controles de mods e pacote")}>
          <div className="mods-preset-row">
            <label className="mods-preset-control">
              <span>{t("Preset do jogo")}</span>
              <select
                value={selectedPresetName}
                onChange={(event) => setSelectedPresetName(event.target.value)}
                disabled={!presets.length || loading || busy || appUpdating}
                aria-label={t("Preset do jogo")}
              >
                <option value="">
                  {presets.length
                    ? t("Sem preset — lista ativa inalterada")
                    : t(snapshot?.presetError ? "Não foi possível ler os presets do jogo." : "Nenhum preset encontrado")}
                </option>
                {presets.map((preset) => (
                  <option key={preset.name} value={preset.name}>
                    {preset.name} · {preset.modIds.length}
                  </option>
                ))}
              </select>
            </label>
            <button
              className="folder-button preset-activate-button"
              type="button"
              onClick={() => void activateSelectedPreset()}
              disabled={!selectedPreset || !modsPath || gameRunning || busy || appUpdating || previewMode || activatingPreset}
              aria-busy={activatingPreset}
            >
              {activatingPreset ? <span className="button-spinner small" aria-hidden="true" /> : <CircleCheck aria-hidden="true" />}
              {t(activatingPreset ? "Ativando preset..." : "Ativar preset")}
            </button>
            <small className={`mods-preset-note${snapshot?.presetError ? " error" : ""}`}>
              {t(snapshot?.presetError ?? "Ativar um preset substitui a lista ativa do jogo. Os presets salvos não serão alterados.")}
            </small>
          </div>

          <div className="mods-controls">
            <span className="mods-result-count">
              {t("{count} selecionados", { count: selectedFolders.length })}
            </span>
            <button className="remove-selected-button" type="button" onClick={() => setPendingRemoval(selectedMods)} disabled={!selectedMods.length || gameRunning || busy || appUpdating || previewMode}>
              <TrashIcon /> {t("Remover selecionados")}
            </button>
          </div>

          <div className="mods-package-row">
            <div className="package-row-copy">
              <div className={`package-version-status ${versionDisplay.tone}`} role="status" aria-live="polite">
                <span className="package-version-mark" aria-hidden="true">
                  {checkingPackageVersion ? <span className="button-spinner small" /> : <PackageVersionIcon state={packageVersion.state} />}
                </span>
                <span className="package-version-copy">
                  <strong>{versionDisplay.title}</strong>
                  <small>{versionDisplay.description}</small>
                </span>
              </div>
              <p>{t("Atualize todos os mods do pacote. Os que saírem dele continuam instalados até você removê-los aqui.")}</p>
            </div>
            <div className="actions">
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
              <button
                className="primary-button"
                type="button"
                onClick={onInstall}
                disabled={!modsPath || gameRunning || checkingPackageVersion || busy || appUpdating || previewMode}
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
              <div className={`progress-track${progress.total <= 0 ? " indeterminate" : ""}`} role="progressbar" aria-valuenow={percent} aria-valuemin={0} aria-valuemax={100} aria-label={progressTitle}>
                <span style={{ transform: progress.total > 0 ? `scaleX(${percent / 100})` : undefined }} />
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

        </aside>
      </div>

      <p className="mods-footnote">
        {t(gameRunning
          ? "O Project Zomboid está aberto. Feche-o ou encerre-o à força antes de atualizar, remover mods ou ativar um preset."
          : "Feche o jogo antes de atualizar, remover mods ou ativar um preset. Os presets salvos no jogo não serão alterados.")}
      </p>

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
              <button className="remove-confirm-button" type="button" onClick={() => void confirmRemoval()} disabled={gameRunning || busy || appUpdating}>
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
      title: t("Verificando versão do pacote"),
      description: t("Consultando a lista de mods no Google Drive."),
    };
  }

  switch (status.state) {
    case "upToDate":
      return {
        tone: "current",
        title: t("Pacote atualizado"),
        description: t("A revisão do pacote confere e as pastas dos mods estão presentes."),
      };
    case "updateAvailable":
      return {
        tone: "outdated",
        title: t("Atualização disponível"),
        description: t("O pacote no Drive mudou ou há mods faltando na pasta local."),
      };
    case "notInstalled":
      return {
        tone: "outdated",
        title: t("Mods não instalados"),
        description: t("Instale o pacote recomendado antes de jogar."),
      };
    case "unavailable":
      return {
        tone: "unavailable",
        title: t("Não foi possível verificar agora"),
        description: t("Confira sua conexão ou tente novamente."),
      };
    default:
      return {
        tone: "unknown",
        title: t("Versão não registrada"),
        description: t("Atualize o pacote uma vez para ativar este aviso."),
      };
  }
}

function PackageVersionIcon({ state }: { state: ModPackageUpdateStatus["state"] }) {
  switch (state) {
    case "upToDate":
      return <CircleCheck />;
    case "updateAvailable":
      return <CircleArrowUp />;
    case "notInstalled":
      return <DownloadIcon />;
    case "unavailable":
      return <CircleAlert />;
    default:
      return <Info />;
  }
}

export default App;
