use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use fs2::available_space;
use futures_util::StreamExt;
use regex::Regex;
use reqwest::{
    Client, Response, StatusCode, Url,
    header::{CONTENT_RANGE, CONTENT_TYPE, RANGE},
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::{fs::OpenOptions as AsyncOpenOptions, io::AsyncWriteExt};
use zip::ZipArchive;

const DRIVE_FILE_ID: &str = "1k6HvJbW2Cpy1X1BvVXaLA3_EfZZmJKzO";
const DRIVE_DOWNLOAD_URL: &str = "https://drive.usercontent.google.com/download?id=1k6HvJbW2Cpy1X1BvVXaLA3_EfZZmJKzO&export=download";
const MODS_DRIVE_FILE_ID: &str = "1KVsZY6cptJLHyqXIQ7H8JGavmionZknl";
const MODS_DRIVE_DOWNLOAD_URL: &str = "https://drive.usercontent.google.com/download?id=1KVsZY6cptJLHyqXIQ7H8JGavmionZknl&export=download";
const ZIP_PASSWORD: &[u8] = b"maeiro";
const EXPECTED_ARCHIVE_SIZE: u64 = 5_240_055_030;
const ESTIMATED_GAME_SIZE: u64 = 10_000_000_000;
const DISK_MARGIN: u64 = 512 * 1024 * 1024;
const MODS_DISK_MARGIN: u64 = 64 * 1024 * 1024;
const MAX_MOD_INFO_SIZE: u64 = 1024 * 1024;
const PROGRESS_EVENT: &str = "install-progress";

#[derive(Default)]
pub struct InstallControl {
    busy: AtomicBool,
    cancelled: Arc<AtomicBool>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Settings {
    install_dir: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LauncherStatus {
    install_dir: String,
    installed: bool,
    busy: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct InstallProgress {
    stage: String,
    completed: u64,
    total: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ModInstallSummary {
    folder_name: String,
    id: String,
    name: String,
    version: Option<String>,
}

struct ModPackage {
    total_uncompressed_size: u64,
    mods: Vec<ModInstallSummary>,
}

#[tauri::command]
fn get_status(
    app: AppHandle,
    control: State<'_, InstallControl>,
) -> Result<LauncherStatus, String> {
    status_for(&app, control.busy.load(Ordering::Relaxed))
}

#[tauri::command]
fn get_mods_path(app: AppHandle) -> Result<String, String> {
    Ok(user_mods_dir(&app)?.to_string_lossy().into_owned())
}

#[tauri::command]
fn set_install_dir(app: AppHandle, install_dir: String) -> Result<LauncherStatus, String> {
    let path = PathBuf::from(&install_dir);
    if !path.is_absolute() || path.file_name().is_none() {
        return Err("Escolha uma pasta válida para instalar o jogo.".into());
    }

    let parent = path
        .parent()
        .ok_or_else(|| "Escolha uma pasta válida para instalar o jogo.".to_string())?;
    if !parent.exists() {
        fs::create_dir_all(parent)
            .map_err(|_| "Não foi possível acessar a pasta escolhida.".to_string())?;
    }

    let mut settings = read_settings(&app)?;
    settings.install_dir = Some(path.to_string_lossy().into_owned());
    write_settings(&app, &settings)?;

    status_for(&app, false)
}

#[tauri::command]
async fn install_game(app: AppHandle, control: State<'_, InstallControl>) -> Result<(), String> {
    if control.busy.swap(true, Ordering::AcqRel) {
        return Err("A instalação já está em andamento.".into());
    }
    control.cancelled.store(false, Ordering::Release);

    let cancelled = control.cancelled.clone();
    let result = install_game_inner(app, cancelled).await;
    control.busy.store(false, Ordering::Release);
    result
}

#[tauri::command]
async fn install_mods(
    app: AppHandle,
    control: State<'_, InstallControl>,
) -> Result<Vec<ModInstallSummary>, String> {
    if control.busy.swap(true, Ordering::AcqRel) {
        return Err("Outra instalação já está em andamento.".into());
    }
    control.cancelled.store(false, Ordering::Release);

    let cancelled = control.cancelled.clone();
    let result = install_mods_inner(app, cancelled).await;
    control.busy.store(false, Ordering::Release);
    result
}

#[tauri::command]
fn cancel_install(control: State<'_, InstallControl>) {
    control.cancelled.store(true, Ordering::Release);
}

#[tauri::command]
fn launch_game(app: AppHandle) -> Result<(), String> {
    let install_dir = selected_install_dir(&app)?;
    if !is_game_install(&install_dir) {
        return Err("A instalação do jogo não foi encontrada. Instale o jogo novamente.".into());
    }

    let mut command = Command::new("cmd.exe");
    command
        .args(["/D", "/C", "Start-PZ-NoSteam.cmd"])
        .current_dir(&install_dir);
    #[cfg(windows)]
    command.creation_flags(0x08000000);

    command.spawn().map_err(|_| {
        "Não foi possível iniciar o jogo pelo script Start-PZ-NoSteam.cmd.".to_string()
    })?;
    Ok(())
}

fn status_for(app: &AppHandle, busy: bool) -> Result<LauncherStatus, String> {
    let install_dir = selected_install_dir(app)?;
    Ok(LauncherStatus {
        installed: is_game_install(&install_dir),
        install_dir: install_dir.to_string_lossy().into_owned(),
        busy,
    })
}

fn selected_install_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let settings = read_settings(app)?;
    if let Some(path) = settings.install_dir {
        return Ok(PathBuf::from(path));
    }

    let home = app
        .path()
        .home_dir()
        .map_err(|_| "Não foi possível encontrar o perfil do usuário.".to_string())?;
    Ok(home.join("Games").join("ProjectZomboid"))
}

fn user_mods_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let home = app
        .path()
        .home_dir()
        .map_err(|_| "Não foi possível encontrar o perfil do usuário.".to_string())?;
    Ok(home.join("Zomboid").join("mods"))
}

fn settings_path(app: &AppHandle) -> Result<PathBuf, String> {
    let directory = app
        .path()
        .app_config_dir()
        .map_err(|_| "Não foi possível acessar as configurações do launcher.".to_string())?;
    fs::create_dir_all(&directory)
        .map_err(|_| "Não foi possível salvar as configurações do launcher.".to_string())?;
    Ok(directory.join("settings.json"))
}

fn read_settings(app: &AppHandle) -> Result<Settings, String> {
    let path = settings_path(app)?;
    if !path.exists() {
        return Ok(Settings::default());
    }

    let bytes = fs::read(path)
        .map_err(|_| "Não foi possível ler as configurações do launcher.".to_string())?;
    serde_json::from_slice(&bytes)
        .map_err(|_| "As configurações do launcher estão inválidas.".to_string())
}

fn write_settings(app: &AppHandle, settings: &Settings) -> Result<(), String> {
    let path = settings_path(app)?;
    let bytes = serde_json::to_vec_pretty(settings)
        .map_err(|_| "Não foi possível salvar as configurações do launcher.".to_string())?;
    fs::write(path, bytes)
        .map_err(|_| "Não foi possível salvar as configurações do launcher.".to_string())
}

fn is_game_install(path: &Path) -> bool {
    path.join("ProjectZomboid64.exe").is_file()
        && path.join("projectzomboid.jar").is_file()
        && path.join("jre64").is_dir()
        && path.join("Start-PZ-NoSteam.cmd").is_file()
        && path.join("pzopt-launch.cmd").is_file()
}

async fn install_game_inner(app: AppHandle, cancelled: Arc<AtomicBool>) -> Result<(), String> {
    let target = selected_install_dir(&app)?;
    if is_game_install(&target) {
        return Err("O jogo já está instalado nessa pasta.".into());
    }
    if target.exists()
        && fs::read_dir(&target)
            .map_err(|e| e.to_string())?
            .next()
            .is_some()
    {
        return Err("A pasta escolhida já contém arquivos. Escolha uma pasta vazia.".into());
    }

    let parent = target
        .parent()
        .ok_or_else(|| "Escolha uma pasta válida para instalar o jogo.".to_string())?;
    fs::create_dir_all(parent)
        .map_err(|_| "Não foi possível criar a pasta escolhida.".to_string())?;

    cleanup_abandoned_staging(parent);
    let archive_path = parent.join(".projectzomboid-launcher-download.zip.part");
    let mut existing_archive_size = fs::metadata(&archive_path).map(|m| m.len()).unwrap_or(0);
    if existing_archive_size > EXPECTED_ARCHIVE_SIZE {
        let _ = fs::remove_file(&archive_path);
        existing_archive_size = 0;
    }

    let free_space = available_space(parent)
        .map_err(|_| "Não foi possível verificar o espaço livre no disco.".to_string())?;
    let required_space = EXPECTED_ARCHIVE_SIZE
        .saturating_sub(existing_archive_size)
        .saturating_add(ESTIMATED_GAME_SIZE)
        .saturating_add(DISK_MARGIN);
    if free_space < required_space {
        let gigabytes = required_space.div_ceil(1_000_000_000);
        return Err(format!(
            "Libere aproximadamente {gigabytes} GB no disco escolhido e tente novamente."
        ));
    }

    download_archive(&app, &archive_path, &cancelled).await?;

    if cancelled.load(Ordering::Acquire) {
        return Err("Instalação cancelada.".into());
    }

    let total_uncompressed = match inspect_archive(&archive_path) {
        Ok(total) => total,
        Err(error) => {
            let _ = fs::remove_file(&archive_path);
            return Err(error);
        }
    };

    let free_space = available_space(parent)
        .map_err(|_| "Não foi possível verificar o espaço livre no disco.".to_string())?;
    if free_space < total_uncompressed.saturating_add(DISK_MARGIN) {
        return Err(
            "O ZIP foi baixado, mas falta espaço para extrair. Libere espaço e tente novamente."
                .into(),
        );
    }

    let staging = staging_path(parent);
    fs::create_dir(&staging)
        .map_err(|_| "Não foi possível preparar a pasta temporária de instalação.".to_string())?;

    let app_for_extract = app.clone();
    let archive_for_extract = archive_path.clone();
    let staging_for_extract = staging.clone();
    let cancelled_for_extract = cancelled.clone();
    let extraction = tokio::task::spawn_blocking(move || {
        extract_archive(
            &app_for_extract,
            &archive_for_extract,
            &staging_for_extract,
            total_uncompressed,
            &cancelled_for_extract,
        )
    })
    .await
    .map_err(|_| "A extração foi interrompida inesperadamente.".to_string())?;

    if let Err(error) = extraction {
        let _ = fs::remove_dir_all(&staging);
        return Err(error);
    }

    if cancelled.load(Ordering::Acquire) {
        let _ = fs::remove_dir_all(&staging);
        return Err("Instalação cancelada.".into());
    }

    let Some(game_root) = find_game_root(&staging, 0) else {
        let _ = fs::remove_dir_all(&staging);
        return Err("O ZIP não contém uma instalação válida do Project Zomboid.".into());
    };

    if target.exists() {
        fs::remove_dir(&target)
            .map_err(|_| "Não foi possível preparar a pasta de destino.".to_string())?;
    }
    fs::rename(&game_root, &target)
        .map_err(|_| "Não foi possível ativar a instalação do jogo.".to_string())?;
    if staging.exists() {
        let _ = fs::remove_dir_all(&staging);
    }

    if !is_game_install(&target) {
        return Err(
            "A instalação terminou, mas os arquivos principais não foram encontrados.".into(),
        );
    }

    let _ = fs::remove_file(archive_path);
    emit_progress(&app, "complete", total_uncompressed, total_uncompressed);
    Ok(())
}

async fn install_mods_inner(
    app: AppHandle,
    cancelled: Arc<AtomicBool>,
) -> Result<Vec<ModInstallSummary>, String> {
    let mods_dir = user_mods_dir(&app)?;
    let profile_dir = mods_dir
        .parent()
        .ok_or_else(|| "Não foi possível acessar a pasta de mods do usuário.".to_string())?;
    ensure_directory(profile_dir, "Não foi possível acessar a pasta do usuário.")?;
    cleanup_mod_staging(profile_dir);

    let archive_path = profile_dir.join(".pz-launcher-mods-download.zip.part");
    let staging = mods_staging_path(profile_dir);
    let backup = mods_backup_path(profile_dir);

    let result = async {
        download_mods_archive(
            profile_dir,
            &archive_path,
            &cancelled,
            |completed, total| {
                emit_progress(&app, "downloading", completed, total);
            },
        )
        .await?;
        if cancelled.load(Ordering::Acquire) {
            return Err("Instalação de mods cancelada.".into());
        }

        let package = inspect_mod_archive(&archive_path)?;
        ensure_directory(&mods_dir, "Não foi possível acessar a pasta de mods.")?;
        let free_space = available_space(profile_dir)
            .map_err(|_| "Não foi possível verificar o espaço livre no disco.".to_string())?;
        let required_space = package
            .total_uncompressed_size
            .saturating_add(MODS_DISK_MARGIN);
        if free_space < required_space {
            let gigabytes = required_space.div_ceil(1_000_000_000);
            return Err(format!(
                "Libere aproximadamente {gigabytes} GB no disco e tente novamente."
            ));
        }

        fs::create_dir(&staging)
            .map_err(|_| "Não foi possível preparar a instalação dos mods.".to_string())?;

        let app_for_extract = app.clone();
        let archive_for_extract = archive_path.clone();
        let staging_for_extract = staging.clone();
        let mods_for_extract = package.mods.clone();
        let cancelled_for_extract = cancelled.clone();
        let extraction = tokio::task::spawn_blocking(move || {
            extract_mod_archive(
                &archive_for_extract,
                &staging_for_extract,
                &mods_for_extract,
                &cancelled_for_extract,
                |completed, total| emit_progress(&app_for_extract, "extracting", completed, total),
            )
        })
        .await
        .map_err(|_| "A extração dos mods foi interrompida inesperadamente.".to_string())?;

        extraction?;
        if cancelled.load(Ordering::Acquire) {
            return Err("Instalação de mods cancelada.".into());
        }

        install_staged_mods(
            &staging,
            &mods_dir,
            &backup,
            &package.mods,
            |completed, total| emit_progress(&app, "installing", completed, total),
        )?;
        emit_progress(
            &app,
            "complete",
            package.mods.len() as u64,
            package.mods.len() as u64,
        );
        Ok(package.mods)
    }
    .await;

    let _ = fs::remove_file(&archive_path);
    if staging.exists() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

async fn download_mods_archive<F>(
    download_dir: &Path,
    archive_path: &Path,
    cancelled: &AtomicBool,
    mut on_progress: F,
) -> Result<u64, String>
where
    F: FnMut(u64, u64),
{
    let client = Client::builder()
        .user_agent("ProjectZomboidLauncher/1.0")
        .connect_timeout(Duration::from_secs(25))
        .build()
        .map_err(|_| "Não foi possível iniciar o download dos mods.".to_string())?;

    let mut response = client
        .get(MODS_DRIVE_DOWNLOAD_URL)
        .send()
        .await
        .map_err(|_| "Não foi possível acessar o Google Drive.".to_string())?;

    if is_html_response(&response) {
        let html = response
            .text()
            .await
            .map_err(|_| "O Google Drive não respondeu corretamente.".to_string())?;
        let confirmed_url = parse_confirmation_url(&html, MODS_DRIVE_FILE_ID)?;
        response = client
            .get(confirmed_url)
            .send()
            .await
            .map_err(|_| "Não foi possível iniciar o download dos mods.".to_string())?;
    }

    if !response.status().is_success() {
        return Err(
            "O Google Drive não conseguiu entregar os mods. Tente novamente mais tarde.".into(),
        );
    }
    if is_html_response(&response) {
        return Err(
            "O Google Drive não liberou o arquivo. Verifique o acesso pelo link e tente novamente."
                .into(),
        );
    }

    let total = if response.status() == StatusCode::PARTIAL_CONTENT {
        let content_range = response
            .headers()
            .get(CONTENT_RANGE)
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| "O Google Drive enviou um download inválido.".to_string())?;
        let (start, total) = parse_content_range(content_range)
            .ok_or_else(|| "O Google Drive enviou um download inválido.".to_string())?;
        if start != 0 {
            return Err("O Google Drive enviou um download incompleto.".into());
        }
        total
    } else {
        response.content_length().unwrap_or(0)
    };

    if total > 0 {
        let free_space = available_space(download_dir)
            .map_err(|_| "Não foi possível verificar o espaço livre no disco.".to_string())?;
        if free_space < total.saturating_add(MODS_DISK_MARGIN) {
            return Err("Libere espaço no disco antes de baixar os mods.".into());
        }
    }

    let mut file = AsyncOpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(archive_path)
        .await
        .map_err(|_| "Não foi possível preparar o download dos mods.".to_string())?;

    let mut completed = 0u64;
    let mut last_update = Instant::now();
    let mut stream = response.bytes_stream();
    loop {
        let next_chunk = tokio::select! {
            chunk = stream.next() => chunk,
            _ = tokio::time::sleep(Duration::from_millis(150)) => {
                if cancelled.load(Ordering::Acquire) {
                    file.flush().await.ok();
                    return Err("Instalação de mods cancelada.".into());
                }
                continue;
            }
        };
        let Some(chunk) = next_chunk else {
            break;
        };
        if cancelled.load(Ordering::Acquire) {
            file.flush().await.ok();
            return Err("Instalação de mods cancelada.".into());
        }
        let chunk = chunk
            .map_err(|_| "O download dos mods foi interrompido. Tente novamente.".to_string())?;
        file.write_all(&chunk)
            .await
            .map_err(|_| "Não foi possível gravar o pacote de mods no disco.".to_string())?;
        completed = completed.saturating_add(chunk.len() as u64);
        if last_update.elapsed() >= Duration::from_millis(180) {
            on_progress(completed, total);
            last_update = Instant::now();
        }
    }
    file.flush()
        .await
        .map_err(|_| "Não foi possível concluir o download dos mods.".to_string())?;

    if completed == 0 || (total > 0 && completed != total) {
        return Err("O pacote de mods está incompleto. Tente novamente.".into());
    }
    on_progress(completed, total.max(completed));
    Ok(completed)
}

fn inspect_mod_archive(path: &Path) -> Result<ModPackage, String> {
    let file =
        File::open(path).map_err(|_| "Não foi possível abrir o pacote de mods.".to_string())?;
    let mut archive = ZipArchive::new(file)
        .map_err(|_| "O pacote de mods está incompleto ou não é compatível.".to_string())?;
    let mut total_uncompressed_size = 0u64;
    let mut seen_paths = HashSet::new();
    let mut mods: BTreeMap<String, (bool, ModInstallSummary)> = BTreeMap::new();

    for index in 0..archive.len() {
        let (relative_path, size, is_directory, is_symlink) = {
            let entry = archive
                .by_index_data(index)
                .map_err(|_| "O pacote de mods está incompleto ou não é compatível.".to_string())?;
            let relative_path = entry
                .enclosed_name()
                .ok_or_else(|| "O pacote contém um caminho de arquivo inválido.".to_string())?;
            let is_symlink = entry
                .unix_mode()
                .is_some_and(|mode| mode & 0o170000 == 0o120000);
            (relative_path, entry.size(), entry.is_dir(), is_symlink)
        };

        if is_symlink {
            return Err("O pacote contém um tipo de arquivo não aceito.".into());
        }

        let path_key = relative_path
            .to_string_lossy()
            .replace('\\', "/")
            .to_ascii_lowercase();
        if !seen_paths.insert(path_key) {
            return Err("O pacote contém caminhos duplicados.".into());
        }
        if !is_directory {
            total_uncompressed_size = total_uncompressed_size
                .checked_add(size)
                .ok_or_else(|| "O tamanho declarado do pacote é inválido.".to_string())?;
        }

        let Some((folder_name, is_common_metadata)) = mod_info_root(&relative_path) else {
            continue;
        };
        if !is_safe_mod_folder_name(&folder_name) {
            return Err("O pacote contém uma pasta de mod inválida.".into());
        }
        if size > MAX_MOD_INFO_SIZE {
            return Err("O pacote contém metadados de mod inválidos.".into());
        }

        let mut metadata_entry = archive.by_index(index).map_err(|_| {
            "O pacote de mods está criptografado ou não pode ser aberto.".to_string()
        })?;
        let mut metadata = String::new();
        metadata_entry
            .read_to_string(&mut metadata)
            .map_err(|_| "Não foi possível ler os metadados de um mod.".to_string())?;
        let summary = parse_mod_info(&metadata, folder_name)?;
        let key = summary.folder_name.to_ascii_lowercase();

        match mods.get(&key) {
            Some((true, _)) if !is_common_metadata => {}
            _ => {
                mods.insert(key, (is_common_metadata, summary));
            }
        }
    }

    let mods = mods
        .into_values()
        .map(|(_, summary)| summary)
        .collect::<Vec<_>>();
    if mods.is_empty() {
        return Err("O ZIP não contém pastas de mods compatíveis.".into());
    }
    if mods
        .iter()
        .map(|mod_info| mod_info.folder_name.to_ascii_lowercase())
        .collect::<HashSet<_>>()
        .len()
        != mods.len()
    {
        return Err("O pacote contém nomes de mods duplicados.".into());
    }

    Ok(ModPackage {
        total_uncompressed_size,
        mods,
    })
}

fn mod_info_root(path: &Path) -> Option<(String, bool)> {
    let components = path
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(value) => value.to_str(),
            _ => None,
        })
        .collect::<Vec<_>>();

    match components.as_slice() {
        [folder, file] if file.eq_ignore_ascii_case("mod.info") => {
            Some(((*folder).to_string(), false))
        }
        [folder, common, file]
            if common.eq_ignore_ascii_case("common") && file.eq_ignore_ascii_case("mod.info") =>
        {
            Some(((*folder).to_string(), true))
        }
        _ => None,
    }
}

fn is_safe_mod_folder_name(name: &str) -> bool {
    if name.is_empty()
        || name.trim_end_matches([' ', '.']) != name
        || name.chars().any(|character| "<>:\"|?*".contains(character))
        || name.starts_with('.')
    {
        return false;
    }

    let stem = name.split('.').next().unwrap_or_default();
    !matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON" | "PRN" | "AUX" | "NUL"
    ) && !(stem.len() == 4
        && (stem.starts_with("COM") || stem.starts_with("LPT"))
        && stem.as_bytes()[3].is_ascii_digit())
}

fn parse_mod_info(contents: &str, folder_name: String) -> Result<ModInstallSummary, String> {
    let mut id = None;
    let mut name = None;
    let mut version = None;

    for line in contents.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match key.trim().to_ascii_lowercase().as_str() {
            "id" => id = Some(value.to_string()),
            "name" => name = Some(value.to_string()),
            "modversion" => version = Some(value.to_string()),
            _ => {}
        }
    }

    let id = id.ok_or_else(|| "Um mod do pacote não tem um ID válido.".to_string())?;
    Ok(ModInstallSummary {
        folder_name,
        name: name.unwrap_or_else(|| id.clone()),
        id,
        version,
    })
}

fn extract_mod_archive<F>(
    archive_path: &Path,
    staging: &Path,
    mods: &[ModInstallSummary],
    cancelled: &AtomicBool,
    mut on_progress: F,
) -> Result<(), String>
where
    F: FnMut(u64, u64),
{
    let file = File::open(archive_path)
        .map_err(|_| "Não foi possível abrir o pacote de mods.".to_string())?;
    let mut archive = ZipArchive::new(file)
        .map_err(|_| "O pacote de mods está incompleto ou não é compatível.".to_string())?;
    let accepted_roots = mods
        .iter()
        .map(|mod_info| mod_info.folder_name.to_ascii_lowercase())
        .collect::<HashSet<_>>();
    let total = inspect_mod_archive(archive_path)?
        .total_uncompressed_size
        .max(1);
    let mut completed = 0u64;
    let mut last_update = Instant::now();
    let mut buffer = vec![0u8; 1024 * 1024];
    on_progress(0, total);

    for index in 0..archive.len() {
        if cancelled.load(Ordering::Acquire) {
            return Err("Instalação de mods cancelada.".into());
        }

        let (relative_path, is_directory, is_symlink) = {
            let entry = archive
                .by_index_data(index)
                .map_err(|_| "O pacote de mods está incompleto ou não é compatível.".to_string())?;
            let relative_path = entry
                .enclosed_name()
                .ok_or_else(|| "O pacote contém um caminho de arquivo inválido.".to_string())?;
            let is_symlink = entry
                .unix_mode()
                .is_some_and(|mode| mode & 0o170000 == 0o120000);
            (relative_path, entry.is_dir(), is_symlink)
        };

        if is_symlink {
            return Err("O pacote contém um tipo de arquivo não aceito.".into());
        }
        let root = relative_path
            .components()
            .next()
            .and_then(|component| component.as_os_str().to_str())
            .ok_or_else(|| "O pacote contém um caminho de arquivo inválido.".to_string())?;
        if !accepted_roots.contains(&root.to_ascii_lowercase()) {
            continue;
        }

        let output_path = staging.join(&relative_path);
        if !output_path.starts_with(staging) {
            return Err("O pacote contém um caminho de arquivo inválido.".into());
        }
        if is_directory {
            fs::create_dir_all(&output_path)
                .map_err(|_| "Não foi possível preparar as pastas dos mods.".to_string())?;
            continue;
        }

        let parent = output_path
            .parent()
            .ok_or_else(|| "O pacote contém um caminho de arquivo inválido.".to_string())?;
        fs::create_dir_all(parent)
            .map_err(|_| "Não foi possível preparar as pastas dos mods.".to_string())?;
        let mut entry = archive.by_index(index).map_err(|_| {
            "O pacote de mods está criptografado ou não pode ser aberto.".to_string()
        })?;
        let mut output = File::create(&output_path)
            .map_err(|_| "Não foi possível extrair os arquivos dos mods.".to_string())?;

        loop {
            if cancelled.load(Ordering::Acquire) {
                return Err("Instalação de mods cancelada.".into());
            }
            let read = entry
                .read(&mut buffer)
                .map_err(|_| "O pacote está corrompido ou não pôde ser extraído.".to_string())?;
            if read == 0 {
                break;
            }
            output
                .write_all(&buffer[..read])
                .map_err(|_| "Não foi possível gravar os arquivos dos mods.".to_string())?;
            completed = completed.saturating_add(read as u64);
            if last_update.elapsed() >= Duration::from_millis(180) {
                on_progress(completed, total);
                last_update = Instant::now();
            }
        }
    }

    on_progress(total, total);
    Ok(())
}

fn install_staged_mods<F>(
    staging: &Path,
    mods_dir: &Path,
    backup_dir: &Path,
    mods: &[ModInstallSummary],
    mut on_progress: F,
) -> Result<(), String>
where
    F: FnMut(u64, u64),
{
    ensure_directory(mods_dir, "Não foi possível acessar a pasta de mods.")?;
    for mod_info in mods {
        if !is_safe_mod_folder_name(&mod_info.folder_name) {
            return Err("O pacote contém uma pasta de mod inválida.".into());
        }
        let staged_mod = staging.join(&mod_info.folder_name);
        if !staged_mod.is_dir() {
            return Err("O pacote contém uma pasta de mod incompleta.".into());
        }
        let destination = mods_dir.join(&mod_info.folder_name);
        if let Ok(metadata) = fs::symlink_metadata(&destination) {
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err("A pasta de destino de um mod não é uma pasta válida.".into());
            }
        }
    }

    let mut backups = Vec::new();
    let existing = mods
        .iter()
        .filter_map(|mod_info| {
            let destination = mods_dir.join(&mod_info.folder_name);
            destination.exists().then_some((mod_info, destination))
        })
        .collect::<Vec<_>>();
    if !existing.is_empty() {
        fs::create_dir(backup_dir)
            .map_err(|_| "Não foi possível preparar a atualização dos mods.".to_string())?;
    }

    for (mod_info, destination) in existing {
        let backup = backup_dir.join(&mod_info.folder_name);
        if fs::rename(&destination, &backup).is_err() {
            if restore_mod_backups(&backups) {
                let _ = fs::remove_dir(backup_dir);
                return Err("Não foi possível preparar a atualização dos mods.".into());
            }
            return Err(
                "A atualização falhou. Os mods anteriores foram mantidos em uma pasta de recuperação."
                    .into(),
            );
        }
        backups.push((backup, destination));
    }

    let mut installed: Vec<PathBuf> = Vec::new();
    for (index, mod_info) in mods.iter().enumerate() {
        let staged_mod = staging.join(&mod_info.folder_name);
        let destination = mods_dir.join(&mod_info.folder_name);
        if fs::rename(&staged_mod, &destination).is_err() {
            let mut removed_new_mods = true;
            for path in installed.iter().rev() {
                if path.exists() && fs::remove_dir_all(path).is_err() {
                    removed_new_mods = false;
                }
            }
            if removed_new_mods && restore_mod_backups(&backups) {
                if backup_dir.exists() {
                    let _ = fs::remove_dir_all(backup_dir);
                }
                return Err("Não foi possível concluir a instalação dos mods.".into());
            }
            return Err(
                "A atualização falhou. Os mods anteriores foram mantidos em uma pasta de recuperação."
                    .into(),
            );
        }
        installed.push(destination);
        on_progress((index + 1) as u64, mods.len() as u64);
    }

    if backup_dir.exists() {
        let _ = fs::remove_dir_all(backup_dir);
    }
    Ok(())
}

fn restore_mod_backups(backups: &[(PathBuf, PathBuf)]) -> bool {
    let mut restored = true;
    for (backup, destination) in backups.iter().rev() {
        if !backup.exists() {
            continue;
        }
        if destination.exists() && fs::remove_dir_all(destination).is_err() {
            restored = false;
            continue;
        }
        if fs::rename(backup, destination).is_err() {
            restored = false;
        }
    }
    restored
}

fn ensure_directory(path: &Path, error: &str) -> Result<(), String> {
    if let Ok(metadata) = fs::symlink_metadata(path) {
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(error.into());
        }
    } else {
        fs::create_dir_all(path).map_err(|_| error.to_string())?;
    }
    Ok(())
}

fn mods_staging_path(parent: &Path) -> PathBuf {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    parent.join(format!(
        ".pz-launcher-mods-staging-{}-{timestamp}",
        std::process::id()
    ))
}

fn mods_backup_path(parent: &Path) -> PathBuf {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    parent.join(format!(
        ".pz-launcher-mods-recovery-{}-{timestamp}",
        std::process::id()
    ))
}

fn cleanup_mod_staging(parent: &Path) {
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };

    for entry in entries.flatten() {
        if !entry
            .file_name()
            .to_string_lossy()
            .starts_with(".pz-launcher-mods-staging-")
            || !entry.file_type().is_ok_and(|kind| kind.is_dir())
        {
            continue;
        }
        let old_enough = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age >= Duration::from_secs(24 * 60 * 60));
        if old_enough {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

async fn download_archive(
    app: &AppHandle,
    archive_path: &Path,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    let mut offset = fs::metadata(archive_path).map(|m| m.len()).unwrap_or(0);
    if offset > EXPECTED_ARCHIVE_SIZE {
        let _ = fs::remove_file(archive_path);
        offset = 0;
    }
    if offset == EXPECTED_ARCHIVE_SIZE {
        return Ok(());
    }

    let client = Client::builder()
        .user_agent("ProjectZomboidLauncher/1.0")
        .connect_timeout(Duration::from_secs(25))
        .build()
        .map_err(|_| "Não foi possível iniciar o download.".to_string())?;

    let mut request = client.get(DRIVE_DOWNLOAD_URL);
    if offset > 0 {
        request = request.header(RANGE, format!("bytes={offset}-"));
    }
    let mut response = request
        .send()
        .await
        .map_err(|_| "Não foi possível acessar o Google Drive.".to_string())?;

    if is_html_response(&response) {
        let html = response
            .text()
            .await
            .map_err(|_| "O Google Drive não respondeu corretamente.".to_string())?;
        let confirmed_url = parse_confirmation_url(&html, DRIVE_FILE_ID)?;
        let mut confirmed_request = client.get(confirmed_url);
        if offset > 0 {
            confirmed_request = confirmed_request.header(RANGE, format!("bytes={offset}-"));
        }
        response = confirmed_request
            .send()
            .await
            .map_err(|_| "Não foi possível iniciar o download do Google Drive.".to_string())?;
    }

    if response.status() == StatusCode::RANGE_NOT_SATISFIABLE && offset == EXPECTED_ARCHIVE_SIZE {
        return Ok(());
    }
    if !response.status().is_success() {
        return Err(
            "O Google Drive não conseguiu entregar o arquivo. Tente novamente mais tarde.".into(),
        );
    }
    if is_html_response(&response) {
        return Err(
            "O Google Drive não liberou o arquivo. Verifique o acesso pelo link e tente novamente."
                .into(),
        );
    }

    let mut append = offset > 0 && response.status() == StatusCode::PARTIAL_CONTENT;
    if response.status() == StatusCode::PARTIAL_CONTENT {
        let content_range = response
            .headers()
            .get(CONTENT_RANGE)
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| "O Google Drive enviou um download inválido.".to_string())?;
        let (start, total) = parse_content_range(content_range)
            .ok_or_else(|| "O Google Drive enviou um download inválido.".to_string())?;
        if start != offset || total != EXPECTED_ARCHIVE_SIZE {
            return Err("O arquivo no Google Drive mudou ou o download está incompleto.".into());
        }
    } else if response.status() == StatusCode::OK {
        append = false;
        offset = 0;
        if response
            .content_length()
            .is_some_and(|length| length != EXPECTED_ARCHIVE_SIZE)
        {
            return Err("O arquivo no Google Drive mudou desde a última verificação.".into());
        }
    }

    if let Some(content_type) = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
    {
        if content_type.contains("text/html") {
            return Err("O Google Drive retornou uma página no lugar do ZIP.".into());
        }
    }

    let mut file_options = AsyncOpenOptions::new();
    if append {
        file_options.append(true).write(true);
    } else {
        file_options.create(true).write(true).truncate(true);
    }
    let mut file = file_options
        .open(archive_path)
        .await
        .map_err(|_| "Não foi possível gravar o ZIP no disco escolhido.".to_string())?;

    let mut completed = offset;
    let mut last_update = Instant::now();
    let mut stream = response.bytes_stream();
    loop {
        let next_chunk = tokio::select! {
            chunk = stream.next() => chunk,
            _ = tokio::time::sleep(Duration::from_millis(150)) => {
                if cancelled.load(Ordering::Acquire) {
                    file.flush().await.ok();
                    return Err("Instalação cancelada.".into());
                }
                continue;
            }
        };
        let Some(chunk) = next_chunk else {
            break;
        };
        if cancelled.load(Ordering::Acquire) {
            file.flush().await.ok();
            return Err("Instalação cancelada.".into());
        }
        let chunk = chunk.map_err(|_| {
            "O download foi interrompido. Tente novamente para continuar.".to_string()
        })?;
        file.write_all(&chunk)
            .await
            .map_err(|_| "Não foi possível gravar o ZIP no disco escolhido.".to_string())?;
        completed = completed.saturating_add(chunk.len() as u64);
        if last_update.elapsed() >= Duration::from_millis(180) {
            emit_progress(app, "downloading", completed, EXPECTED_ARCHIVE_SIZE);
            last_update = Instant::now();
        }
    }
    file.flush()
        .await
        .map_err(|_| "Não foi possível concluir o arquivo baixado.".to_string())?;

    let actual_size = fs::metadata(archive_path)
        .map_err(|_| "Não foi possível verificar o ZIP baixado.".to_string())?
        .len();
    if actual_size != EXPECTED_ARCHIVE_SIZE {
        return Err("O download ainda não terminou. Tente novamente para continuar.".into());
    }

    emit_progress(
        app,
        "downloading",
        EXPECTED_ARCHIVE_SIZE,
        EXPECTED_ARCHIVE_SIZE,
    );
    Ok(())
}

fn is_html_response(response: &Response) -> bool {
    response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.contains("text/html"))
}

fn parse_confirmation_url(html: &str, expected_file_id: &str) -> Result<Url, String> {
    if html.len() > 128 * 1024 {
        return Err("O Google Drive retornou uma página inesperada.".into());
    }

    let form_regex =
        Regex::new(r#"(?is)<form\b[^>]*>"#).map_err(|_| "Erro ao ler a confirmação do Drive.")?;
    let form = form_regex
        .find_iter(html)
        .map(|m| m.as_str())
        .find(|tag| attribute(tag, "id").as_deref() == Some("download-form"))
        .ok_or_else(|| "O Google Drive bloqueou o download deste arquivo.".to_string())?;
    let action = attribute(form, "action")
        .ok_or_else(|| "O Google Drive retornou uma confirmação inválida.".to_string())?
        .replace("&amp;", "&");
    let mut url = Url::parse(&action)
        .map_err(|_| "O Google Drive retornou uma confirmação inválida.".to_string())?;
    if url.scheme() != "https" || url.host_str() != Some("drive.usercontent.google.com") {
        return Err("O Google Drive retornou uma confirmação inválida.".into());
    }

    let input_regex =
        Regex::new(r#"(?is)<input\b[^>]*>"#).map_err(|_| "Erro ao ler a confirmação do Drive.")?;
    let mut file_id_matches = false;
    for input in input_regex.find_iter(html).map(|m| m.as_str()) {
        if attribute(input, "type").as_deref() != Some("hidden") {
            continue;
        }
        let Some(name) = attribute(input, "name") else {
            continue;
        };
        let Some(value) = attribute(input, "value") else {
            continue;
        };
        if name == "id" && value == expected_file_id {
            file_id_matches = true;
        }
        url.query_pairs_mut().append_pair(&name, &value);
    }

    if !file_id_matches {
        return Err("O Google Drive retornou uma confirmação para outro arquivo.".into());
    }
    Ok(url)
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    let pattern = format!(
        r#"(?i)\b{}\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#,
        regex::escape(name)
    );
    let regex = Regex::new(&pattern).ok()?;
    let captures = regex.captures(tag)?;
    (1..=3).find_map(|index| captures.get(index).map(|value| value.as_str().to_string()))
}

fn parse_content_range(value: &str) -> Option<(u64, u64)> {
    let range = value.strip_prefix("bytes ")?;
    let (bounds, total) = range.split_once('/')?;
    let (start, _) = bounds.split_once('-')?;
    Some((start.parse().ok()?, total.parse().ok()?))
}

fn inspect_archive(path: &Path) -> Result<u64, String> {
    let file = File::open(path).map_err(|_| "Não foi possível abrir o ZIP baixado.".to_string())?;
    let archive = ZipArchive::new(file)
        .map_err(|_| "O ZIP está incompleto ou não é compatível.".to_string())?;
    let mut total = 0u64;
    for index in 0..archive.len() {
        let entry = archive
            .by_index_data(index)
            .map_err(|_| "O ZIP está incompleto ou não é compatível.".to_string())?;
        total = total
            .checked_add(entry.size())
            .ok_or_else(|| "O tamanho declarado do ZIP é inválido.".to_string())?;
    }
    Ok(total)
}

fn extract_archive(
    app: &AppHandle,
    archive_path: &Path,
    staging: &Path,
    total: u64,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    let file = File::open(archive_path)
        .map_err(|_| "Não foi possível abrir o ZIP baixado.".to_string())?;
    let mut archive = ZipArchive::new(file)
        .map_err(|_| "O ZIP está incompleto ou não é compatível.".to_string())?;
    let mut completed = 0u64;
    let mut last_update = Instant::now();
    let mut buffer = vec![0u8; 1024 * 1024];
    emit_progress(app, "extracting", 0, total.max(1));

    for index in 0..archive.len() {
        if cancelled.load(Ordering::Acquire) {
            return Err("Instalação cancelada.".into());
        }

        let mut entry = archive.by_index_decrypt(index, ZIP_PASSWORD).map_err(|_| {
            "Não foi possível abrir o ZIP. Verifique a senha e tente novamente.".to_string()
        })?;
        let relative_path = entry
            .enclosed_name()
            .ok_or_else(|| "O ZIP contém um caminho de arquivo inválido.".to_string())?
            .to_path_buf();
        let output_path = staging.join(relative_path);
        if !output_path.starts_with(staging) {
            return Err("O ZIP contém um caminho de arquivo inválido.".into());
        }
        if entry
            .unix_mode()
            .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            return Err("O ZIP contém um tipo de arquivo não aceito.".into());
        }

        if entry.is_dir() {
            fs::create_dir_all(&output_path)
                .map_err(|_| "Não foi possível criar uma pasta do jogo.".to_string())?;
            continue;
        }

        let parent = output_path
            .parent()
            .ok_or_else(|| "O ZIP contém um caminho de arquivo inválido.".to_string())?;
        fs::create_dir_all(parent)
            .map_err(|_| "Não foi possível criar uma pasta do jogo.".to_string())?;
        let mut output = File::create(&output_path)
            .map_err(|_| "Não foi possível extrair um arquivo do jogo.".to_string())?;

        loop {
            if cancelled.load(Ordering::Acquire) {
                return Err("Instalação cancelada.".into());
            }
            let read = entry
                .read(&mut buffer)
                .map_err(|_| "O ZIP está corrompido ou a senha não confere.".to_string())?;
            if read == 0 {
                break;
            }
            output
                .write_all(&buffer[..read])
                .map_err(|_| "Não foi possível gravar os arquivos do jogo.".to_string())?;
            completed = completed.saturating_add(read as u64);
            if last_update.elapsed() >= Duration::from_millis(180) {
                emit_progress(app, "extracting", completed, total.max(1));
                last_update = Instant::now();
            }
        }
    }

    emit_progress(app, "extracting", total, total.max(1));
    Ok(())
}

fn find_game_root(path: &Path, depth: usize) -> Option<PathBuf> {
    if is_game_install(path) {
        return Some(path.to_path_buf());
    }
    if depth >= 4 {
        return None;
    }

    for entry in fs::read_dir(path).ok()? {
        let entry = entry.ok()?;
        if entry.file_type().ok()?.is_dir() {
            if let Some(root) = find_game_root(&entry.path(), depth + 1) {
                return Some(root);
            }
        }
    }
    None
}

fn staging_path(parent: &Path) -> PathBuf {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    parent.join(format!(
        ".pz-launcher-staging-{}-{timestamp}",
        std::process::id()
    ))
}

fn cleanup_abandoned_staging(parent: &Path) {
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };

    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with(".pz-launcher-staging-")
            || !entry.file_type().is_ok_and(|kind| kind.is_dir())
        {
            continue;
        }
        let old_enough = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age >= Duration::from_secs(24 * 60 * 60));
        if old_enough {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

fn emit_progress(app: &AppHandle, stage: &str, completed: u64, total: u64) {
    let _ = app.emit(
        PROGRESS_EVENT,
        InstallProgress {
            stage: stage.to_string(),
            completed,
            total,
        },
    );
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(InstallControl::default())
        .invoke_handler(tauri::generate_handler![
            get_status,
            get_mods_path,
            set_install_dir,
            install_game,
            install_mods,
            cancel_install,
            launch_game
        ])
        .run(tauri::generate_context!())
        .expect("failed to run Tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::{AesMode, write::SimpleFileOptions};

    #[test]
    fn drive_confirmation_form_keeps_the_file_identity() {
        let html = r#"
            <form id="download-form" action="https://drive.usercontent.google.com/download" method="get">
              <input type="hidden" name="id" value="1k6HvJbW2Cpy1X1BvVXaLA3_EfZZmJKzO">
              <input type="hidden" name="export" value="download">
              <input type="hidden" name="confirm" value="confirm-token">
              <input type="hidden" name="uuid" value="confirmation-id">
            </form>
        "#;

        let url = parse_confirmation_url(html, DRIVE_FILE_ID).unwrap();
        let query = url
            .query_pairs()
            .map(|(key, value)| (key.into_owned(), value.into_owned()))
            .collect::<std::collections::HashMap<_, _>>();

        assert_eq!(url.scheme(), "https");
        assert_eq!(url.host_str(), Some("drive.usercontent.google.com"));
        assert_eq!(query.get("id").map(String::as_str), Some(DRIVE_FILE_ID));
        assert_eq!(
            query.get("confirm").map(String::as_str),
            Some("confirm-token")
        );
        assert_eq!(
            query.get("uuid").map(String::as_str),
            Some("confirmation-id")
        );
    }

    #[test]
    fn drive_confirmation_accepts_the_mod_archive_id() {
        let html = r#"
            <form id="download-form" action="https://drive.usercontent.google.com/download" method="get">
              <input type="hidden" name="id" value="1KVsZY6cptJLHyqXIQ7H8JGavmionZknl">
              <input type="hidden" name="confirm" value="mods-confirm-token">
            </form>
        "#;

        let url = parse_confirmation_url(html, MODS_DRIVE_FILE_ID).unwrap();
        let query = url
            .query_pairs()
            .map(|(key, value)| (key.into_owned(), value.into_owned()))
            .collect::<std::collections::HashMap<_, _>>();

        assert_eq!(
            query.get("id").map(String::as_str),
            Some(MODS_DRIVE_FILE_ID)
        );
        assert!(parse_confirmation_url(html, DRIVE_FILE_ID).is_err());
    }

    #[test]
    fn content_range_reports_offset_and_complete_size() {
        assert_eq!(
            parse_content_range("bytes 1024-2047/5240055030"),
            Some((1024, EXPECTED_ARCHIVE_SIZE))
        );
    }

    #[test]
    fn mod_archive_recognizes_build_42_common_metadata() {
        let directory = temp_test_dir("mods-metadata");
        let archive_path = directory.join("mods.zip");
        write_test_mod_archive(&archive_path);

        let package = inspect_mod_archive(&archive_path).unwrap();
        assert_eq!(package.mods.len(), 1);
        assert_eq!(package.mods[0].folder_name, "Viewpoint");
        assert_eq!(package.mods[0].id, "Viewpoint");
        assert_eq!(package.mods[0].version.as_deref(), Some("0.1.7"));
        assert!(package.total_uncompressed_size > 0);

        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn installing_a_mod_replaces_only_that_folder() {
        let directory = temp_test_dir("mods-replace");
        let archive_path = directory.join("mods.zip");
        let staging = directory.join("staging");
        let mods_dir = directory.join("Zomboid").join("mods");
        let backup = directory.join("recovery");
        write_test_mod_archive(&archive_path);
        fs::create_dir_all(&staging).unwrap();
        fs::create_dir_all(mods_dir.join("Viewpoint")).unwrap();
        fs::create_dir_all(mods_dir.join("ZombieBuddy")).unwrap();
        fs::write(mods_dir.join("Viewpoint").join("old.txt"), "old version").unwrap();
        fs::write(
            mods_dir.join("ZombieBuddy").join("keep.txt"),
            "keep this mod",
        )
        .unwrap();

        let package = inspect_mod_archive(&archive_path).unwrap();
        extract_mod_archive(
            &archive_path,
            &staging,
            &package.mods,
            &AtomicBool::new(false),
            |_, _| {},
        )
        .unwrap();
        install_staged_mods(&staging, &mods_dir, &backup, &package.mods, |_, _| {}).unwrap();

        assert!(
            mods_dir
                .join("Viewpoint")
                .join("common")
                .join("mod.info")
                .is_file()
        );
        assert!(
            mods_dir
                .join("Viewpoint")
                .join("42")
                .join("media")
                .join("java")
                .join("client")
                .join("Viewpoint.jar")
                .is_file()
        );
        assert!(!mods_dir.join("Viewpoint").join("old.txt").exists());
        assert_eq!(
            fs::read_to_string(mods_dir.join("ZombieBuddy").join("keep.txt")).unwrap(),
            "keep this mod"
        );
        assert!(!backup.exists());

        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn mod_archive_rejects_paths_outside_the_package() {
        let directory = temp_test_dir("mods-path-traversal");
        let archive_path = directory.join("unsafe.zip");
        let mut writer = zip::ZipWriter::new(File::create(&archive_path).unwrap());
        writer
            .start_file("../outside/mod.info", SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"id=Outside").unwrap();
        writer.finish().unwrap();

        assert!(inspect_mod_archive(&archive_path).is_err());
        fs::remove_dir_all(directory).unwrap();
    }

    fn temp_test_dir(name: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "pz-launcher-{name}-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn write_test_mod_archive(path: &Path) {
        let mut writer = zip::ZipWriter::new(File::create(path).unwrap());
        let options = SimpleFileOptions::default();
        writer
            .start_file("Viewpoint/common/mod.info", options)
            .unwrap();
        writer
            .write_all(b"name=Viewpoint\nid=Viewpoint\nmodversion=0.1.7\n")
            .unwrap();
        writer
            .start_file("Viewpoint/42/media/java/client/Viewpoint.jar", options)
            .unwrap();
        writer.write_all(b"test jar data").unwrap();
        writer.finish().unwrap();
    }

    #[test]
    fn encrypted_zip_entry_opens_with_the_launcher_password() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let archive_path = std::env::temp_dir().join(format!(
            "pz-launcher-encrypted-test-{}-{unique}.zip",
            std::process::id()
        ));

        let mut writer = zip::ZipWriter::new(File::create(&archive_path).unwrap());
        let options = SimpleFileOptions::default().with_aes_encryption(AesMode::Aes256, "maeiro");
        writer.start_file("sample.txt", options).unwrap();
        writer.write_all(b"Project Zomboid").unwrap();
        writer.finish().unwrap();

        let file = File::open(&archive_path).unwrap();
        let mut archive = ZipArchive::new(file).unwrap();
        let mut entry = archive.by_index_decrypt(0, ZIP_PASSWORD).unwrap();
        let mut contents = String::new();
        entry.read_to_string(&mut contents).unwrap();

        let _ = fs::remove_file(archive_path);
        assert_eq!(contents, "Project Zomboid");
    }
}
