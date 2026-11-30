use std::{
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
const ZIP_PASSWORD: &[u8] = b"maeiro";
const EXPECTED_ARCHIVE_SIZE: u64 = 5_240_055_030;
const ESTIMATED_GAME_SIZE: u64 = 10_000_000_000;
const DISK_MARGIN: u64 = 512 * 1024 * 1024;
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

#[tauri::command]
fn get_status(
    app: AppHandle,
    control: State<'_, InstallControl>,
) -> Result<LauncherStatus, String> {
    status_for(&app, control.busy.load(Ordering::Relaxed))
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
        let confirmed_url = parse_confirmation_url(&html)?;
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

fn parse_confirmation_url(html: &str) -> Result<Url, String> {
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
        if name == "id" && value == DRIVE_FILE_ID {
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
            set_install_dir,
            install_game,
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

        let url = parse_confirmation_url(html).unwrap();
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
    fn content_range_reports_offset_and_complete_size() {
        assert_eq!(
            parse_content_range("bytes 1024-2047/5240055030"),
            Some((1024, EXPECTED_ARCHIVE_SIZE))
        );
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
