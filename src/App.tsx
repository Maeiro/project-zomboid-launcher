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
  stage: "downloading" | "extracting" | "complete";
  completed: number;
  total: number;
};

function formatGigabytes(bytes: number) {
  const value = (bytes / 1_000_000_000).toFixed(1).replace(".", ",");
  return value + " GB";
}

function progressPercent(progress: InstallProgress | null) {
  if (!progress || progress.total <= 0) return 0;
  return Math.min(100, Math.round((progress.completed / progress.total) * 100));
}

function App() {
  const [status, setStatus] = useState<LauncherStatus | null>(null);
  const [progress, setProgress] = useState<InstallProgress | null>(null);
  const [busy, setBusy] = useState(false);
  const [cancelling, setCancelling] = useState(false);
  const [message, setMessage] = useState("");
  const [messageType, setMessageType] = useState<"error" | "success">("success");

  async function refreshStatus() {
    const next = await invoke<LauncherStatus>("get_status");
    setStatus(next);
  }

  useEffect(() => {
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

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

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
      try {
        await invoke("launch_game");
      } catch (error) {
        setMessage(String(error));
        setMessageType("error");
      }
      return;
    }

    setBusy(true);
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
      setBusy(false);
      setCancelling(false);
      setProgress(null);
      refreshStatus().catch(() => undefined);
    }
  }

  async function cancel() {
    setCancelling(true);
    await invoke("cancel_install");
  }

  const percent = progressPercent(progress);
  const progressTitle =
    progress?.stage === "extracting" ? "Preparando os arquivos" : "Baixando o pacote";
  const buttonLabel = busy
    ? progress?.stage === "extracting"
      ? "Extraindo..."
      : "Baixando..."
    : status?.installed
      ? "Jogar agora"
      : "Baixar e instalar";

  return (
    <main className="launcher">
      <header className="topbar">
        <div className="brand">
          <img className="brand-logo" src={logoImage} alt="Project Zomboid" />
          <span className="brand-divider" />
          <span className="launcher-label">LAUNCHER</span>
        </div>

        <div className={"install-state " + (status?.installed ? "is-ready" : "")}>
          <span className="state-dot" />
          {status?.installed ? "Pronto para jogar" : "Instalação da comunidade"}
        </div>
      </header>

      <section className="content">
        <div className="hero">
          <div className="hero-copy">
            <div className="eyebrow">
              <span className="eyebrow-line" />
              SUA PRÓXIMA HISTÓRIA COMEÇA AQUI
            </div>
            <h1>
              O mundo acabou.
              <br />
              <span>Seu jogo não.</span>
            </h1>
            <p className="hero-description">
              Instale esta versão do Project Zomboid com poucos cliques e deixe o
              launcher cuidar dos arquivos.
            </p>

            <div className="package-info">
              <div className="package-icon" aria-hidden="true">
                <svg viewBox="0 0 24 24">
                  <path d="M4 7.5 12 3l8 4.5v9L12 21l-8-4.5z" />
                  <path d="m4.5 7.8 7.5 4.3 7.5-4.3M12 12v8.5M8 5.3l8 4.5" />
                </svg>
              </div>
              <div>
                <strong>Pacote completo</strong>
                <span>5,2 GB de download · reserve 16 GB livres</span>
              </div>
            </div>
          </div>

          <div className="hero-art" aria-hidden="true">
            <img className="hero-background" src={heroImage} alt="" />
            <div className="art-caption">
              <span>DIA 01</span>
              <span>SOBREVIVER É O COMEÇO</span>
            </div>
          </div>
        </div>

        <section className="install-card" aria-label="Instalação do jogo">
          <div className="card-top">
            <div>
              <span className="section-kicker">
                {status?.installed ? "TUDO PRONTO" : "COMECE POR AQUI"}
              </span>
              <h2>{status?.installed ? "Sobreviva mais um dia." : "Prepare seu abrigo."}</h2>
            </div>
            <div className="card-number" aria-hidden="true">
              01
            </div>
          </div>

          <p className="card-description">
            {status?.installed
              ? "A instalação está pronta. Seus arquivos de jogo estão no seu computador."
              : "O launcher baixa, confere e instala os arquivos. Reserve cerca de 16 GB livres."}
          </p>

          <div className="folder-row">
            <div className="folder-icon" aria-hidden="true">
              <svg viewBox="0 0 24 24">
                <path d="M3.5 6.5h6l2 2h9v9a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z" />
                <path d="M3.5 9h17" />
              </svg>
            </div>
            <div className="folder-copy">
              <span>PASTA DO JOGO</span>
              <strong title={status?.installDir}>{status?.installDir ?? "Carregando..."}</strong>
            </div>
            <button
              className="folder-button"
              type="button"
              onClick={chooseFolder}
              disabled={busy}
              aria-label="Escolher pasta do jogo"
            >
              Alterar
            </button>
          </div>

          {busy && progress && (
            <div className="progress-panel">
              <div className="progress-heading">
                <span>{progressTitle}</span>
                <strong>{percent}%</strong>
              </div>
              <div
                className="progress-track"
                role="progressbar"
                aria-valuenow={percent}
                aria-valuemin={0}
                aria-valuemax={100}
                aria-label={progressTitle}
              >
                <span style={{ width: percent + "%" }} />
              </div>
              <div className="progress-meta">
                <span>
                  {formatGigabytes(progress.completed)}{" "}
                  {progress.stage === "extracting" ? "extraídos" : "baixados"}
                </span>
                <span>{formatGigabytes(progress.total)}</span>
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
              onClick={start}
              disabled={!status || busy}
            >
              <span>{buttonLabel}</span>
              <svg viewBox="0 0 24 24" aria-hidden="true">
                {status?.installed ? (
                  <path d="m9 5 10 7-10 7z" />
                ) : (
                  <path d="M12 3v12m-5-5 5 5 5-5M5 17v3h14v-3" />
                )}
              </svg>
            </button>
            {busy && (
              <button
                className="cancel-button"
                type="button"
                onClick={cancel}
                disabled={cancelling}
              >
                {cancelling ? "Cancelando..." : "Cancelar"}
              </button>
            )}
          </div>

          <div className="card-footnote">
            <span className="shield-icon" aria-hidden="true">
              <svg viewBox="0 0 20 20">
                <path d="M10 2.5 16 5v4.6c0 3.7-2.5 6.3-6 7.9-3.5-1.6-6-4.2-6-7.9V5z" />
                <path d="m7.4 9.9 1.7 1.7 3.6-3.8" />
              </svg>
            </span>
            Após a instalação, o pacote baixado é removido automaticamente.
          </div>
        </section>
      </section>

      <footer className="footer">
        <span>PROJECT ZOMBOID COMMUNITY LAUNCHER</span>
        <span>FEITO PARA CONTINUAR VIVO</span>
      </footer>
    </main>
  );
}

export default App;
