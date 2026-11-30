import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import heroImage from "./assets/pz-hero.webp";
import logoImage from "./assets/pz-logo.png";
import "./App.css";

type LauncherStatus = {
  installDir: string;
  installed: boolean;
  busy: boolean;
};

type InstallProgress = {
  stage: "downloading" | "extracting" | "installing" | "complete";
  completed: number;
  total: number;
};

type ModInstallSummary = {
  folderName: string;
  id: string;
  name: string;
  version: string | null;
};

type Page = "game" | "mods";

function formatFileSize(bytes: number) {
  const gigabyte = 1_000_000_000;
  const value = bytes >= gigabyte ? bytes / gigabyte : bytes / 1_000_000;
  const unit = bytes >= gigabyte ? "GB" : "MB";
  return value.toFixed(1).replace(".", ",") + " " + unit;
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
  const [page, setPage] = useState<Page>(modsPreview ? "mods" : "game");
  const [progress, setProgress] = useState<InstallProgress | null>(null);
  const [operation, setOperation] = useState<Page | null>(null);
  const [launching, setLaunching] = useState(preview === "launching");
  const [cancelling, setCancelling] = useState(false);
  const [message, setMessage] = useState("");
  const [messageType, setMessageType] = useState<"error" | "success">("success");

  async function refreshStatus() {
    const next = await invoke<LauncherStatus>("get_status");
    setStatus(next);
  }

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
    invoke<string>("get_mods_path").then(setModsPath).catch(() => setModsPath(null));

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [previewMode]);

  async function chooseFolder() {
    try {
      const selected = await open({
        directory: true,
        multiple: false,
        title: "Escolha a pasta do jogo",
      });
      if (!selected || Array.isArray(selected)) return;
      const next = await invoke<LauncherStatus>("set_install_dir", {
        installDir: selected,
      });
      setStatus(next);
      setMessage("");
    } catch {
      setMessage("Não foi possível usar essa pasta. Escolha outra e tente novamente.");
      setMessageType("error");
    }
  }

  async function start() {
    setMessage("");
    if (status?.installed) {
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
      return;
    }

    setOperation("game");
    setCancelling(false);
    setProgress({ stage: "downloading", completed: 0, total: 5_240_055_030 });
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
      const mods = await invoke<ModInstallSummary[]>("install_mods");
      const names = mods.map((mod) => mod.name || mod.id).join(", ");
      setMessage(mods.length === 1 ? `${names} instalado com sucesso.` : `${mods.length} mods instalados: ${names}.`);
      setMessageType("success");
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
  const percent = progressPercent(progress);
  const progressTitle = progress?.stage === "installing"
    ? "Atualizando a pasta de mods"
    : progress?.stage === "extracting"
      ? operation === "mods" ? "Extraindo mods" : "Preparando os arquivos"
      : operation === "mods" ? "Baixando mods" : "Baixando o pacote";
  const buttonLabel = launching
    ? "Iniciando o jogo..."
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
        <nav className="section-tabs" role="tablist" aria-label="Seções do launcher">
          <button
            className={"section-tab " + (page === "game" ? "active" : "")}
            type="button"
            role="tab"
            aria-selected={page === "game"}
            onClick={() => {
              setPage("game");
              setMessage("");
            }}
            disabled={busy || launching}
          >
            Jogo
          </button>
          <button
            className={"section-tab " + (page === "mods" ? "active" : "")}
            type="button"
            role="tab"
            aria-selected={page === "mods"}
            onClick={() => {
              setPage("mods");
              setMessage("");
            }}
            disabled={busy || launching}
          >
            Mods
          </button>
        </nav>
      </header>

      <section className="content">
        <img className="scene-backdrop" src={heroImage} alt="" aria-hidden="true" />
        <section
          className="launch-panel"
          aria-label={page === "mods" ? "Instalação de mods" : "Project Zomboid"}
        >
          <div className="launch-status">
            {page === "game" && (
              <span className={"state-dot " + (status?.installed ? "ready" : "")} />
            )}
            <h1 className="panel-title">
              {page === "mods"
                ? "Mods do pacote"
                : status?.installed
                  ? "Pronto para jogar"
                  : "Instale o jogo"}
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
              <span>{page === "mods" ? "Pasta de mods" : "Pasta do jogo"}</span>
              <strong title={page === "mods" ? modsPath ?? undefined : status?.installDir}>
                {page === "mods" ? modsPath ?? "Carregando..." : status?.installDir ?? "Carregando..."}
              </strong>
            </div>
            {page === "game" && (
              <button
                className="folder-button"
                type="button"
                onClick={chooseFolder}
                disabled={busy || launching || previewMode}
                aria-label="Escolher pasta do jogo"
              >
                Alterar
              </button>
            )}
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
                aria-valuetext={progress.total > 0 ? `${percent}%` : "Calculando tamanho"}
                aria-label={progressTitle}
              >
                <span style={{ width: percent + "%" }} />
              </div>
              <div className="progress-meta">
                {progress.stage === "installing" ? (
                  <span>
                    {progress.completed} de {progress.total} mods atualizados
                  </span>
                ) : (
                  <>
                    <span>
                      {formatFileSize(progress.completed)}{" "}
                      {progress.stage === "extracting" ? "extraídos" : "baixados"}
                    </span>
                    <span>{progress.total > 0 ? formatFileSize(progress.total) : ""}</span>
                  </>
                )}
              </div>
            </div>
          )}

          {message && (
            <div className={"message " + messageType} role="status">
              <span className="message-mark">{messageType === "error" ? "!" : "✓"}</span>
              <span>{message}</span>
            </div>
          )}

          <div className="actions">
            <button
              className="primary-button"
              type="button"
              onClick={page === "mods" ? installMods : start}
              disabled={page === "mods" ? !modsPath || busy || launching || previewMode : !status || busy || launching || previewMode}
              aria-busy={busy || launching}
            >
              <span aria-live="polite">{buttonLabel}</span>
              {launching && page === "game" ? (
                <span className="button-spinner" aria-hidden="true" />
              ) : (
                <svg viewBox="0 0 24 24" aria-hidden="true">
                  {page === "game" && status?.installed ? (
                    <path d="m9 5 10 7-10 7z" />
                  ) : (
                    <path d="M12 3v12m-5-5 5 5 5-5M5 17v3h14v-3" />
                  )}
                </svg>
              )}
            </button>
            {busy && (
              <button
                className="cancel-button"
                type="button"
                onClick={cancel}
                disabled={cancelling || progress?.stage === "installing"}
              >
                {progress?.stage === "installing"
                  ? "Finalizando..."
                  : cancelling
                    ? "Cancelando..."
                    : "Cancelar"}
              </button>
            )}
          </div>

          {page === "game" && !status?.installed && !busy && (
            <p className="storage-note">5,2 GB para baixar · 16 GB livres</p>
          )}
          {page === "mods" && !busy && (
            <p className="storage-note">Feche o jogo antes de instalar ou atualizar mods.</p>
          )}
        </section>
      </section>
    </main>
  );
}

export default App;
