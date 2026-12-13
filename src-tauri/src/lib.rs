use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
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

use base64::Engine;
use fs2::available_space;
use futures_util::StreamExt;
use regex::Regex;
use reqwest::{
    Client, Response, StatusCode, Url,
    header::{CONTENT_RANGE, CONTENT_TYPE, RANGE},
};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::{fs::OpenOptions as AsyncOpenOptions, io::AsyncWriteExt};
use zip::ZipArchive;

const DRIVE_FILE_ID: &str = "1k6HvJbW2Cpy1X1BvVXaLA3_EfZZmJKzO";
const DRIVE_DOWNLOAD_URL: &str = "https://drive.usercontent.google.com/download?id=1k6HvJbW2Cpy1X1BvVXaLA3_EfZZmJKzO&export=download";
const MODS_DRIVE_FOLDER_ID: &str = "1pAIjDbIxr7i2kjouTanhicFdZmQ6DqIC";
const MODS_DRIVE_FOLDER_URL: &str =
    "https://drive.google.com/drive/folders/1pAIjDbIxr7i2kjouTanhicFdZmQ6DqIC";
const ZOMBIE_BUDDY_ARCHIVE_ID: &str = "1LixjaS8L0XJd_Esd12-yWO79k7Wdpgir";
const ZOMBIE_BUDDY_ARCHIVE_SHA256: &str =
    "476178c390679eb88f9a7c105d2507724ff98186f5600f4b52e12a017a52aca7";
const PZOPT_RELEASES_API_URL: &str =
    "https://api.github.com/repos/xD3I/PZ_Optimization/releases?per_page=50";
const MAX_REMOTE_MANIFEST_SIZE: u64 = 4 * 1024 * 1024;
const MAX_DRIVE_LIST_RESPONSE_SIZE: u64 = 8 * 1024 * 1024;
const MAX_GITHUB_RELEASES_RESPONSE_SIZE: u64 = 4 * 1024 * 1024;
const MAX_INTEGRATION_ARCHIVE_SIZE: u64 = 128 * 1024 * 1024;
const MAX_INTEGRATION_EXTRACTED_SIZE: u64 = 1024 * 1024 * 1024;
const MAX_REMOTE_DRIVE_FILES: usize = 10_000;
const GITHUB_RELEASES_API_URL: &str =
    "https://api.github.com/repos/Maeiro/project-zomboid-launcher/releases?per_page=10";
const ZIP_PASSWORD: &[u8] = b"maeiro";
#[cfg(test)]
const EXPECTED_ARCHIVE_SIZE: u64 = 5_240_055_030;
const ESTIMATED_GAME_SIZE: u64 = 10_000_000_000;
const DISK_MARGIN: u64 = 512 * 1024 * 1024;
const MODS_DISK_MARGIN: u64 = 64 * 1024 * 1024;
const MAX_MOD_INFO_SIZE: u64 = 1024 * 1024;
const PROGRESS_EVENT: &str = "install-progress";
const COMMUNITY_SERVER_NAME: &str = "Maeiro";
const COMMUNITY_SERVER_HOST: &str = "maeiro.ddns.net";
const COMMUNITY_SERVER_PORT: u16 = 16261;
const COMMUNITY_SERVER_PASSWORD: &str = "batata";

#[derive(Default)]
pub struct InstallControl {
    busy: AtomicBool,
    cancelled: Arc<AtomicBool>,
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Settings {
    install_dir: Option<String>,
    #[serde(default)]
    steam_install_dir: Option<String>,
    #[serde(default)]
    mods_dir: Option<String>,
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    launch_script: Option<String>,
    #[serde(default)]
    game_archive_url: Option<String>,
    #[serde(default)]
    mods_folder_url: Option<String>,
    #[serde(default)]
    auto_activate_package_mods: Option<bool>,
    #[serde(default)]
    append_package_mods: Option<bool>,
    #[serde(default)]
    auto_sort_mod_load_order: Option<bool>,
    #[serde(default)]
    close_launcher_on_game_start: Option<bool>,
    #[serde(default)]
    no_steam_mode: Option<bool>,
    #[serde(default)]
    launch_via_steam: Option<bool>,
    #[serde(default)]
    launch_integrations_enabled: Option<bool>,
    #[serde(default)]
    pz_optimization_enabled: Option<bool>,
    #[serde(default)]
    zombie_buddy_enabled: Option<bool>,
    #[serde(default)]
    missing_integrations_prompt_dismissed_for: Vec<String>,
    #[serde(default)]
    font_size: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LauncherStatus {
    install_dir: String,
    installed: bool,
    busy: bool,
}

#[derive(Deserialize)]
struct GitHubRelease {
    tag_name: String,
    name: Option<String>,
    published_at: Option<String>,
    body: Option<String>,
    draft: bool,
    prerelease: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LauncherReleaseNote {
    version: String,
    title: String,
    published_at: Option<String>,
    body: String,
}

#[derive(Deserialize)]
struct PzOptRelease {
    draft: bool,
    prerelease: bool,
    published_at: Option<String>,
    assets: Vec<PzOptReleaseAsset>,
}

#[derive(Deserialize)]
struct PzOptReleaseAsset {
    name: String,
    browser_download_url: String,
    size: u64,
}

#[derive(Deserialize)]
struct ZombieBuddyPackageManifest {
    format: u32,
    #[serde(rename = "runtimeFiles")]
    runtime_files: ZombieBuddyRuntimeHashes,
}

#[derive(Deserialize)]
struct ZombieBuddyRuntimeHashes {
    #[serde(rename = "zbNativeDll")]
    zb_native_dll: String,
    #[serde(rename = "zombieBuddyJar")]
    zombie_buddy_jar: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MoveInstallationResult {
    original_removed: bool,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct GameProcess {
    process_id: u32,
    name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LauncherSettingsSnapshot {
    language: String,
    steam_install_dir: Option<String>,
    custom_steam_install_dir: bool,
    mods_dir: String,
    custom_mods_dir: bool,
    launch_script: String,
    custom_launch_script: bool,
    game_archive_url: String,
    custom_game_archive_url: bool,
    mods_folder_url: String,
    custom_mods_folder_url: bool,
    auto_activate_package_mods: bool,
    append_package_mods: bool,
    auto_sort_mod_load_order: bool,
    close_launcher_on_game_start: bool,
    no_steam_mode: bool,
    launch_via_steam: bool,
    pz_optimization_enabled: bool,
    zombie_buddy_enabled: bool,
    pz_optimization_detected: bool,
    zombie_buddy_detected: bool,
    launch_install_available: bool,
    missing_integrations_prompt_dismissed: bool,
    font_size: String,
}

#[derive(Clone, Copy, Default)]
struct LaunchIntegrationDetection {
    pz_optimization: bool,
    zombie_buddy: bool,
}

impl LaunchIntegrationDetection {
    fn enabled(self, settings: &Settings) -> LaunchIntegrationPreferences {
        let legacy_enabled = settings.launch_integrations_enabled;
        LaunchIntegrationPreferences {
            pz_optimization: settings
                .pz_optimization_enabled
                .or(legacy_enabled)
                .unwrap_or(self.pz_optimization),
            zombie_buddy: settings
                .zombie_buddy_enabled
                .or(legacy_enabled)
                .unwrap_or(self.zombie_buddy),
        }
    }
}

#[derive(Clone, Copy, Default)]
struct LaunchIntegrationPreferences {
    pz_optimization: bool,
    zombie_buddy: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct InstallProgress {
    stage: String,
    completed: u64,
    total: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct ModInstallSummary {
    folder_name: String,
    id: String,
    name: String,
    version: Option<String>,
    supported_builds: Vec<String>,
    #[serde(default)]
    available_mod_ids: Vec<String>,
    #[serde(default)]
    active_mod_ids: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InstalledMod {
    folder_name: String,
    id: String,
    name: String,
    version: Option<String>,
    supported_builds: Vec<String>,
    has_thumbnail: bool,
    in_last_package: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InstalledModsSnapshot {
    mods: Vec<InstalledMod>,
    package_known: bool,
    presets: Vec<SavedModPreset>,
    preset_error: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkshopModSelection {
    workshop_item_id: String,
    folder_name: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkshopMod {
    workshop_item_id: String,
    folder_name: String,
    id: String,
    available_mod_ids: Vec<String>,
    name: String,
    version: Option<String>,
    supported_builds: Vec<String>,
    required_mod_ids: Vec<String>,
    has_thumbnail: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkshopModImportEntry {
    workshop_item_id: String,
    folder_name: String,
    id: String,
    name: String,
    is_dependency: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkshopModImportPlan {
    entries: Vec<WorkshopModImportEntry>,
    replacement_folders: Vec<String>,
    unresolved_dependencies: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkshopModImportResult {
    entries: Vec<WorkshopModImportEntry>,
    unresolved_dependencies: Vec<String>,
}

#[derive(Clone)]
struct WorkshopModSource {
    item: WorkshopMod,
    path: PathBuf,
    dependency: bool,
}

struct ResolvedWorkshopModImport {
    sources: Vec<WorkshopModSource>,
    replacement_folders: Vec<String>,
    unresolved_dependencies: Vec<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct SavedModPreset {
    name: String,
    mod_ids: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InstallModsResult {
    mods: Vec<ModInstallSummary>,
    package_manifest_saved: bool,
    active_mods_updated: bool,
    active_mod_count: usize,
    active_mods_error: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ModPackageUpdateStatus {
    state: String,
}

struct RemoteModsManifest {
    fingerprint: String,
    mods: Vec<RemoteModArchive>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemoteModArchive {
    folder_name: String,
    archive_size: u64,
    sha256: String,
    id: String,
    name: String,
    active_mod_ids: Vec<String>,
    file_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DistributionManifest {
    version: u32,
    mods: Vec<DistributionManifestMod>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DistributionManifestMod {
    folder_name: String,
    id: String,
    name: String,
    archive_file: String,
    archive_size: u64,
    sha256: String,
    #[serde(default)]
    active_mod_ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DriveFileList {
    #[serde(default)]
    files: Vec<DriveFile>,
    next_page_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DriveFile {
    id: String,
    name: String,
    mime_type: String,
    size: Option<String>,
}

struct GoogleDriveSource {
    file_id: String,
    download_url: Url,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ModRemovalFailure {
    folder_name: String,
    reason: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RemoveModsResult {
    removed: Vec<String>,
    failed: Vec<ModRemovalFailure>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct PackageManifest {
    mods: Vec<ModInstallSummary>,
    #[serde(default)]
    source_revision: Option<String>,
    #[serde(default)]
    archive_hashes: BTreeMap<String, String>,
}

#[derive(Clone)]
struct ModInfoLocation {
    priority: u8,
    version: Option<String>,
}

#[derive(Default)]
struct ModInfoFields {
    id: Option<String>,
    name: Option<String>,
    version: Option<String>,
    poster: Option<String>,
    icon: Option<String>,
    category: Option<String>,
    load_first: Option<String>,
    load_last: Option<String>,
    require: Vec<String>,
    load_mod_after: Vec<String>,
    load_mod_before: Vec<String>,
}

#[derive(Default)]
struct ModLoadOrderRules {
    require: Vec<String>,
    after: Vec<String>,
    before: Vec<String>,
    load_first: Option<ModLoadPlacement>,
    load_last: Option<ModLoadPlacement>,
    category: Option<String>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ModLoadPlacement {
    On,
    Category,
    #[default]
    Off,
}

#[derive(Default)]
struct ActiveModOrderInfo {
    id: String,
    name: String,
    category: String,
    rules: ModLoadOrderRules,
    content_dirs: Vec<PathBuf>,
    has_metadata: bool,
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
fn get_running_game_processes(app: AppHandle) -> Result<Vec<GameProcess>, String> {
    running_game_processes(&game_process_search_dir(&app)?)
}

#[tauri::command]
fn force_stop_game(app: AppHandle) -> Result<usize, String> {
    let install_dir = game_process_search_dir(&app)?;
    let processes = running_game_processes(&install_dir)?;
    let mut stopped = 0;

    for process in processes {
        let still_running = running_game_processes(&install_dir)?
            .iter()
            .any(|candidate| {
                candidate.process_id == process.process_id
                    && candidate.name.eq_ignore_ascii_case(&process.name)
            });
        if !still_running {
            continue;
        }

        let mut command = Command::new("taskkill.exe");
        command.args(["/PID", &process.process_id.to_string(), "/T", "/F"]);
        #[cfg(windows)]
        command.creation_flags(0x08000000);
        let output = command
            .output()
            .map_err(|_| "Não foi possível encerrar o jogo. Tente novamente.".to_string())?;
        if output.status.success() {
            stopped += 1;
        } else if running_game_processes(&install_dir)?
            .iter()
            .any(|candidate| candidate.process_id == process.process_id)
        {
            return Err("Não foi possível encerrar o jogo. Tente novamente.".into());
        }
    }

    Ok(stopped)
}

fn running_game_processes(install_dir: &Path) -> Result<Vec<GameProcess>, String> {
    #[cfg(windows)]
    {
        let quoted_install_dir = normalized_path_string(install_dir).replace('\'', "''");
        let script = format!(
            "$ErrorActionPreference = 'Stop'; $installDir = [System.IO.Path]::GetFullPath('{quoted_install_dir}').TrimEnd([char]'\\'); $processes = @(Get-CimInstance -ClassName Win32_Process | Where-Object {{ $gameExecutable = $_.Name -match '^(ProjectZomboid(?:32|64)?)\\.exe$'; $exeMatches = $_.ExecutablePath -and $_.ExecutablePath.StartsWith($installDir + '\\', [StringComparison]::OrdinalIgnoreCase); $commandMatches = $_.CommandLine -and $_.CommandLine.IndexOf($installDir + '\\', [StringComparison]::OrdinalIgnoreCase) -ge 0; $javaFromInstall = $_.Name -match '^javaw?\\.exe$' -and ($exeMatches -or $commandMatches); $gameExecutable -or $javaFromInstall }}); ConvertTo-Json -InputObject @($processes | ForEach-Object {{ [PSCustomObject]@{{ processId = [int]$_.ProcessId; name = [string]$_.Name }} }}) -Compress"
        );
        let mut command = Command::new("powershell.exe");
        command.args(["-NoProfile", "-NonInteractive", "-Command", &script]);
        command.creation_flags(0x08000000);
        let output = command
            .output()
            .map_err(|_| "Não foi possível verificar se o jogo está em execução.".to_string())?;
        if !output.status.success() {
            return Err("Não foi possível verificar se o jogo está em execução.".into());
        }
        let output = String::from_utf8_lossy(&output.stdout);
        return serde_json::from_str(&output)
            .map_err(|_| "Não foi possível verificar se o jogo está em execução.".to_string());
    }

    #[cfg(not(windows))]
    {
        let _ = install_dir;
        Ok(Vec::new())
    }
}

#[tauri::command]
fn get_mods_path(app: AppHandle) -> Result<String, String> {
    Ok(normalized_path_string(&user_mods_dir(&app)?))
}

#[tauri::command]
fn open_configured_folder(app: AppHandle, folder: String) -> Result<(), String> {
    let (path, missing_error) = match folder.as_str() {
        "game" => (
            selected_install_dir(&app)?,
            "A pasta do jogo não existe ou não pode ser acessada.",
        ),
        "mods" => (
            user_mods_dir(&app)?,
            "A pasta de mods não existe ou não pode ser acessada.",
        ),
        _ => return Err("A pasta solicitada não é válida.".into()),
    };

    if !path.is_dir() {
        return Err(missing_error.into());
    }
    let path = normalize_windows_path(&path);

    #[cfg(windows)]
    {
        Command::new("explorer.exe")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|_| "Não foi possível abrir a pasta no Explorer.".into())
    }

    #[cfg(not(windows))]
    {
        let _ = path;
        Err("Abrir pastas no Explorer está disponível apenas no Windows.".into())
    }
}

#[tauri::command]
fn get_launcher_settings(app: AppHandle) -> Result<LauncherSettingsSnapshot, String> {
    let settings = read_settings(&app)?;
    let install_dir = selected_install_dir(&app)?;
    #[cfg(windows)]
    let detected_steam_install_dir =
        steam_game_install_dir().map(|path| normalized_path_string(&path));
    #[cfg(not(windows))]
    let detected_steam_install_dir = None;
    let steam_install_dir = settings
        .steam_install_dir
        .clone()
        .or(detected_steam_install_dir);
    let integrations_dir = selected_launch_install_dir(&settings, &install_dir);
    let launch_integrations = integrations_dir
        .as_deref()
        .map(detect_launch_integrations)
        .unwrap_or_default();
    let missing_integrations_prompt_dismissed = integrations_dir.as_deref().is_some_and(|path| {
        settings
            .missing_integrations_prompt_dismissed_for
            .iter()
            .any(|dismissed| same_normalized_path(dismissed, path))
    });
    let launch_script = settings
        .launch_script
        .clone()
        .unwrap_or_else(|| normalized_path_string(&install_dir.join("Start-PZ-NoSteam.cmd")));

    Ok(LauncherSettingsSnapshot {
        language: settings
            .language
            .as_deref()
            .filter(|language| matches!(*language, "en" | "pt-BR"))
            .unwrap_or("en")
            .to_string(),
        steam_install_dir,
        custom_steam_install_dir: settings.steam_install_dir.is_some(),
        mods_dir: normalized_path_string(&user_mods_dir(&app)?),
        custom_mods_dir: settings.mods_dir.is_some(),
        launch_script,
        custom_launch_script: settings.launch_script.is_some(),
        game_archive_url: settings
            .game_archive_url
            .clone()
            .unwrap_or_else(|| DRIVE_DOWNLOAD_URL.to_string()),
        custom_game_archive_url: settings.game_archive_url.is_some(),
        mods_folder_url: settings
            .mods_folder_url
            .clone()
            .unwrap_or_else(|| MODS_DRIVE_FOLDER_URL.to_string()),
        custom_mods_folder_url: settings.mods_folder_url.is_some(),
        auto_activate_package_mods: settings.auto_activate_package_mods.unwrap_or(true),
        append_package_mods: settings.append_package_mods.unwrap_or(false),
        auto_sort_mod_load_order: settings.auto_sort_mod_load_order.unwrap_or(true),
        close_launcher_on_game_start: settings.close_launcher_on_game_start.unwrap_or(false),
        no_steam_mode: settings.no_steam_mode.unwrap_or(true),
        launch_via_steam: settings.launch_via_steam.unwrap_or(false),
        pz_optimization_enabled: launch_integrations.enabled(&settings).pz_optimization,
        zombie_buddy_enabled: launch_integrations.enabled(&settings).zombie_buddy,
        pz_optimization_detected: launch_integrations.pz_optimization,
        zombie_buddy_detected: launch_integrations.zombie_buddy,
        launch_install_available: integrations_dir.as_deref().is_some_and(is_game_install),
        missing_integrations_prompt_dismissed,
        font_size: settings
            .font_size
            .as_deref()
            .filter(|size| matches!(*size, "compact" | "standard" | "large"))
            .unwrap_or("compact")
            .to_string(),
    })
}

#[tauri::command]
fn set_launcher_language(
    app: AppHandle,
    language: String,
) -> Result<LauncherSettingsSnapshot, String> {
    if !matches!(language.as_str(), "en" | "pt-BR") {
        return Err("Selecione um idioma compatível.".into());
    }

    let mut settings = read_settings(&app)?;
    settings.language = Some(language);
    write_settings(&app, &settings)?;
    get_launcher_settings(app)
}

#[tauri::command]
async fn get_launcher_release_notes() -> Result<Vec<LauncherReleaseNote>, String> {
    let client = Client::builder()
        .user_agent("ProjectZomboidLauncher/1.0")
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|_| "Não foi possível iniciar a conexão com o GitHub.".to_string())?;
    let response = client
        .get(GITHUB_RELEASES_API_URL)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|_| "Não foi possível conectar ao GitHub. Verifique sua conexão.".to_string())?;
    if !response.status().is_success() {
        return Err("Não foi possível carregar os patch notes do GitHub agora.".into());
    }

    let bytes = read_limited_response(
        response,
        MAX_GITHUB_RELEASES_RESPONSE_SIZE,
        "A resposta de patch notes do GitHub é grande demais.",
    )
    .await?;
    let releases: Vec<GitHubRelease> = serde_json::from_slice(&bytes)
        .map_err(|_| "O GitHub retornou uma lista de patch notes inválida.".to_string())?;

    Ok(releases
        .into_iter()
        .filter(|release| !release.draft && !release.prerelease && !release.tag_name.is_empty())
        .take(5)
        .map(|release| LauncherReleaseNote {
            version: release.tag_name,
            title: release.name.unwrap_or_default(),
            published_at: release.published_at,
            body: release.body.unwrap_or_default(),
        })
        .collect())
}

#[tauri::command]
fn set_mod_activation_options(
    app: AppHandle,
    auto_activate_package_mods: bool,
    append_package_mods: bool,
) -> Result<LauncherSettingsSnapshot, String> {
    let mut settings = read_settings(&app)?;
    settings.auto_activate_package_mods = Some(auto_activate_package_mods);
    settings.append_package_mods = Some(append_package_mods);
    write_settings(&app, &settings)?;
    get_launcher_settings(app)
}

#[tauri::command]
fn set_auto_sort_mod_load_order(
    app: AppHandle,
    enabled: bool,
) -> Result<LauncherSettingsSnapshot, String> {
    let mut settings = read_settings(&app)?;
    settings.auto_sort_mod_load_order = Some(enabled);
    write_settings(&app, &settings)?;
    get_launcher_settings(app)
}

#[tauri::command]
fn set_close_launcher_on_game_start(
    app: AppHandle,
    enabled: bool,
) -> Result<LauncherSettingsSnapshot, String> {
    let mut settings = read_settings(&app)?;
    settings.close_launcher_on_game_start = Some(enabled);
    write_settings(&app, &settings)?;
    get_launcher_settings(app)
}

#[tauri::command]
fn set_no_steam_mode(app: AppHandle, enabled: bool) -> Result<LauncherSettingsSnapshot, String> {
    let mut settings = read_settings(&app)?;
    settings.no_steam_mode = Some(enabled);
    write_settings(&app, &settings)?;
    get_launcher_settings(app)
}

#[tauri::command]
fn set_launch_via_steam(app: AppHandle, enabled: bool) -> Result<LauncherSettingsSnapshot, String> {
    let mut settings = read_settings(&app)?;
    let local_install_dir = selected_install_dir(&app)?;
    let previous_install_dir = selected_launch_install_dir(&settings, &local_install_dir);
    let mut next_settings = settings.clone();
    next_settings.launch_via_steam = Some(enabled);
    let next_install_dir = selected_launch_install_dir(&next_settings, &local_install_dir);
    for install_dir in [previous_install_dir.as_deref(), next_install_dir.as_deref()]
        .into_iter()
        .flatten()
    {
        if !running_game_processes(install_dir)?.is_empty() {
            return Err("Feche o Project Zomboid antes de alterar o modo de inicialização.".into());
        }
    }

    if let Some(install_dir) = next_install_dir
        .as_deref()
        .filter(|path| is_game_install(path))
    {
        sync_game_json_launch_args(install_dir, &next_settings)?;
    }
    settings = next_settings;
    write_settings(&app, &settings)?;
    get_launcher_settings(app)
}

#[tauri::command]
fn set_launch_integration_enabled(
    app: AppHandle,
    integration: String,
    enabled: bool,
) -> Result<LauncherSettingsSnapshot, String> {
    let mut settings = read_settings(&app)?;
    match integration.as_str() {
        "pzOptimization" => settings.pz_optimization_enabled = Some(enabled),
        "zombieBuddy" => settings.zombie_buddy_enabled = Some(enabled),
        _ => return Err("Selecione uma integração de inicialização válida.".into()),
    }
    let install_dir = launch_install_dir_from_settings(&app, &settings)?;
    if !running_game_processes(&install_dir)?.is_empty() {
        return Err(
            "Feche o Project Zomboid antes de alterar os complementos de inicialização.".into(),
        );
    }
    if is_game_install(&install_dir) {
        sync_game_json_launch_args(&install_dir, &settings)?;
    }
    write_settings(&app, &settings)?;
    get_launcher_settings(app)
}

#[tauri::command]
fn dismiss_missing_integrations_prompt(app: AppHandle) -> Result<LauncherSettingsSnapshot, String> {
    let mut settings = read_settings(&app)?;
    let target = launch_install_dir_from_settings(&app, &settings)?;
    let target = normalized_path_string(&target);
    settings
        .missing_integrations_prompt_dismissed_for
        .retain(|path| !path.eq_ignore_ascii_case(&target));
    settings
        .missing_integrations_prompt_dismissed_for
        .push(target);
    if settings.missing_integrations_prompt_dismissed_for.len() > 20 {
        let excess = settings.missing_integrations_prompt_dismissed_for.len() - 20;
        settings
            .missing_integrations_prompt_dismissed_for
            .drain(0..excess);
    }
    write_settings(&app, &settings)?;
    get_launcher_settings(app)
}

#[tauri::command]
async fn install_launch_integration(
    app: AppHandle,
    control: State<'_, InstallControl>,
    integration: String,
) -> Result<LauncherSettingsSnapshot, String> {
    if !matches!(integration.as_str(), "pzOptimization" | "zombieBuddy") {
        return Err("Selecione uma integração de inicialização válida.".into());
    }
    if control.busy.swap(true, Ordering::AcqRel) {
        return Err("Aguarde a operação atual terminar.".into());
    }
    control.cancelled.store(false, Ordering::Release);

    let app_for_install = app.clone();
    let cancelled = control.cancelled.clone();
    let result = async move {
        let settings = read_settings(&app_for_install)?;
        let install_dir = launch_install_dir_from_settings(&app_for_install, &settings)?;
        if !is_game_install(&install_dir) {
            return Err("A instalação do jogo selecionada não foi encontrada.".into());
        }
        if !running_game_processes(&install_dir)?.is_empty() {
            return Err("Feche o Project Zomboid antes de instalar complementos.".into());
        }

        match integration.as_str() {
            "pzOptimization" => {
                install_pz_optimization(&app_for_install, &install_dir, &cancelled).await?;
            }
            "zombieBuddy" => {
                install_zombie_buddy(&app_for_install, &install_dir, &settings, cancelled.clone())
                    .await?;
            }
            _ => unreachable!(),
        }

        let mut updated = read_settings(&app_for_install)?;
        match integration.as_str() {
            "pzOptimization" => updated.pz_optimization_enabled = Some(true),
            "zombieBuddy" => updated.zombie_buddy_enabled = Some(true),
            _ => unreachable!(),
        }
        write_settings(&app_for_install, &updated)?;
        emit_progress(&app_for_install, "complete", 1, 1);
        get_launcher_settings(app_for_install)
    }
    .await;

    control.busy.store(false, Ordering::Release);
    if result.is_err() {
        emit_progress(&app, "complete", 0, 1);
    }
    result
}

#[tauri::command]
fn set_launcher_font_size(
    app: AppHandle,
    font_size: String,
) -> Result<LauncherSettingsSnapshot, String> {
    if !matches!(font_size.as_str(), "compact" | "standard" | "large") {
        return Err("Escolha um tamanho de fonte válido.".into());
    }

    let mut settings = read_settings(&app)?;
    settings.font_size = Some(font_size);
    write_settings(&app, &settings)?;
    get_launcher_settings(app)
}

#[tauri::command]
fn close_launcher(app: AppHandle) {
    app.exit(0);
}

#[tauri::command]
fn set_mods_dir(
    app: AppHandle,
    mods_dir: Option<String>,
) -> Result<LauncherSettingsSnapshot, String> {
    let mut settings = read_settings(&app)?;
    settings.mods_dir = mods_dir.map(|path| validate_mods_dir(&path)).transpose()?;
    write_settings(&app, &settings)?;
    get_launcher_settings(app)
}

#[tauri::command]
fn set_steam_install_dir(
    app: AppHandle,
    steam_install_dir: Option<String>,
) -> Result<LauncherSettingsSnapshot, String> {
    let mut settings = read_settings(&app)?;
    settings.steam_install_dir = steam_install_dir
        .map(|path| validate_steam_install_dir(&path))
        .transpose()?;
    write_settings(&app, &settings)?;
    get_launcher_settings(app)
}

#[tauri::command]
fn set_launch_script(
    app: AppHandle,
    launch_script: Option<String>,
) -> Result<LauncherSettingsSnapshot, String> {
    let mut settings = read_settings(&app)?;
    settings.launch_script = launch_script
        .map(|path| validate_launch_script(&path))
        .transpose()?;
    write_settings(&app, &settings)?;
    get_launcher_settings(app)
}

#[tauri::command]
fn set_game_archive_url(
    app: AppHandle,
    game_archive_url: Option<String>,
) -> Result<LauncherSettingsSnapshot, String> {
    let mut settings = read_settings(&app)?;
    settings.game_archive_url = game_archive_url
        .map(|url| validate_google_drive_url(&url))
        .transpose()?;
    write_settings(&app, &settings)?;
    get_launcher_settings(app)
}

#[tauri::command]
fn set_mods_folder_url(
    app: AppHandle,
    mods_folder_url: Option<String>,
) -> Result<LauncherSettingsSnapshot, String> {
    let mut settings = read_settings(&app)?;
    settings.mods_folder_url = mods_folder_url
        .map(|url| validate_google_drive_folder_url(&url))
        .transpose()?;
    write_settings(&app, &settings)?;
    get_launcher_settings(app)
}

#[tauri::command]
async fn get_installed_mods(app: AppHandle) -> Result<InstalledModsSnapshot, String> {
    tokio::task::spawn_blocking(move || installed_mods_snapshot(&app))
        .await
        .map_err(|_| "Não foi possível carregar a lista de mods.".to_string())?
}

#[tauri::command]
async fn get_workshop_mods(app: AppHandle) -> Result<Vec<WorkshopMod>, String> {
    tokio::task::spawn_blocking(move || {
        workshop_mod_sources(&app)
            .map(|sources| sources.into_iter().map(|source| source.item).collect())
    })
    .await
    .map_err(|_| "Não foi possível carregar os mods do Workshop.".to_string())?
}

#[tauri::command]
async fn get_workshop_mod_thumbnail(
    app: AppHandle,
    workshop_item_id: String,
    folder_name: String,
) -> Result<Option<String>, String> {
    tokio::task::spawn_blocking(move || {
        let source = workshop_mod_source_for_selection(
            &app,
            &WorkshopModSelection {
                workshop_item_id,
                folder_name,
            },
        )?;
        workshop_thumbnail_data(&source.path)
    })
    .await
    .map_err(|_| "Não foi possível carregar a miniatura do mod.".to_string())?
}

#[tauri::command]
async fn prepare_workshop_mod_import(
    app: AppHandle,
    selections: Vec<WorkshopModSelection>,
) -> Result<WorkshopModImportPlan, String> {
    tokio::task::spawn_blocking(move || {
        let import = resolve_workshop_mod_import(&app, selections)?;
        Ok(WorkshopModImportPlan {
            entries: workshop_import_entries(&import.sources),
            replacement_folders: import.replacement_folders,
            unresolved_dependencies: import.unresolved_dependencies,
        })
    })
    .await
    .map_err(|_| "Não foi possível preparar a cópia dos mods.".to_string())?
}

#[tauri::command]
async fn install_workshop_mods(
    app: AppHandle,
    selections: Vec<WorkshopModSelection>,
    replace_folders: Vec<String>,
    control: State<'_, InstallControl>,
) -> Result<WorkshopModImportResult, String> {
    if !running_game_processes(&selected_install_dir(&app)?)?.is_empty() {
        return Err("Feche o Project Zomboid antes de atualizar ou remover mods.".into());
    }
    if control.busy.swap(true, Ordering::AcqRel) {
        return Err("Aguarde a operação atual terminar.".into());
    }
    control.cancelled.store(false, Ordering::Release);
    emit_progress(&app, "copying", 0, 0);

    let cancelled = control.cancelled.clone();
    let result = tokio::task::spawn_blocking(move || {
        install_workshop_mods_inner(app.clone(), selections, replace_folders, cancelled)
    })
    .await
    .map_err(|_| "A cópia dos mods foi interrompida inesperadamente.".to_string());
    control.busy.store(false, Ordering::Release);
    result?
}

#[tauri::command]
async fn activate_mod_preset(app: AppHandle, preset_name: String) -> Result<usize, String> {
    tokio::task::spawn_blocking(move || activate_saved_mod_preset(&app, &preset_name))
        .await
        .map_err(|_| "Não foi possível ativar o preset do jogo.".to_string())?
}

#[tauri::command]
async fn check_mods_package_update(app: AppHandle) -> Result<ModPackageUpdateStatus, String> {
    let Some(manifest) = read_package_manifest(&app) else {
        return Ok(ModPackageUpdateStatus {
            state: "notInstalled".into(),
        });
    };

    let PackageManifest {
        mods: package_mods,
        source_revision,
        archive_hashes,
    } = manifest;
    let mods_dir = user_mods_dir(&app)?;
    let package_mods_installed =
        tokio::task::spawn_blocking(move || package_mods_are_installed(&mods_dir, &package_mods))
            .await
            .map_err(|_| "Não foi possível conferir os mods instalados.".to_string())??;
    if !package_mods_installed {
        return Ok(ModPackageUpdateStatus {
            state: "updateAvailable".into(),
        });
    }

    let latest = fetch_remote_mods_manifest(&app).await?;
    let state = if source_revision.as_deref() == Some(&latest.fingerprint)
        && archive_hashes_match(&archive_hashes, &latest.mods)
    {
        "upToDate"
    } else {
        "updateAvailable"
    };

    Ok(ModPackageUpdateStatus {
        state: state.into(),
    })
}

#[tauri::command]
async fn get_installed_mod_thumbnail(
    app: AppHandle,
    folder_name: String,
) -> Result<Option<String>, String> {
    tokio::task::spawn_blocking(move || installed_mod_thumbnail(&app, &folder_name))
        .await
        .map_err(|_| "Não foi possível carregar a miniatura do mod.".to_string())?
}

#[tauri::command]
async fn remove_installed_mods(
    app: AppHandle,
    folder_names: Vec<String>,
    control: State<'_, InstallControl>,
) -> Result<RemoveModsResult, String> {
    if !running_game_processes(&selected_install_dir(&app)?)?.is_empty() {
        return Err("Feche o Project Zomboid antes de atualizar ou remover mods.".into());
    }
    if control.busy.swap(true, Ordering::AcqRel) {
        return Err("Aguarde a operação atual terminar.".into());
    }

    let app_for_remove = app.clone();
    let result = tokio::task::spawn_blocking(move || {
        remove_installed_mods_inner(&app_for_remove, folder_names, |completed, total| {
            emit_progress(&app_for_remove, "removing", completed, total);
        })
    })
    .await
    .map_err(|_| "A remoção dos mods foi interrompida inesperadamente.".to_string());
    control.busy.store(false, Ordering::Release);
    result?
}

#[tauri::command]
fn set_install_dir(app: AppHandle, install_dir: String) -> Result<LauncherStatus, String> {
    let path = normalize_windows_path(Path::new(&install_dir));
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
    settings.install_dir = Some(normalized_path_string(&path));
    write_settings(&app, &settings)?;

    status_for(&app, false)
}

#[tauri::command]
async fn move_game_installation(
    app: AppHandle,
    destination_parent: String,
    control: State<'_, InstallControl>,
) -> Result<MoveInstallationResult, String> {
    if !running_game_processes(&selected_install_dir(&app)?)?.is_empty() {
        return Err("Feche o Project Zomboid antes de mover ou excluir a instalação.".into());
    }
    if control.busy.swap(true, Ordering::AcqRel) {
        return Err("Aguarde a operação atual terminar.".into());
    }

    let app_for_move = app.clone();
    let result = tokio::task::spawn_blocking(move || {
        move_game_installation_inner(&app_for_move, &destination_parent)
    })
    .await
    .map_err(|_| "A movimentação da instalação foi interrompida inesperadamente.".to_string());
    control.busy.store(false, Ordering::Release);
    result?
}

#[tauri::command]
async fn delete_game_installation(
    app: AppHandle,
    control: State<'_, InstallControl>,
) -> Result<(), String> {
    if !running_game_processes(&selected_install_dir(&app)?)?.is_empty() {
        return Err("Feche o Project Zomboid antes de mover ou excluir a instalação.".into());
    }
    if control.busy.swap(true, Ordering::AcqRel) {
        return Err("Aguarde a operação atual terminar.".into());
    }

    let app_for_delete = app.clone();
    let result =
        tokio::task::spawn_blocking(move || delete_game_installation_inner(&app_for_delete))
            .await
            .map_err(|_| "A exclusão da instalação foi interrompida inesperadamente.".to_string());
    control.busy.store(false, Ordering::Release);
    result?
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
) -> Result<InstallModsResult, String> {
    if !running_game_processes(&selected_install_dir(&app)?)?.is_empty() {
        return Err("Feche o Project Zomboid antes de atualizar ou remover mods.".into());
    }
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
async fn launch_game(
    app: AppHandle,
    control: State<'_, InstallControl>,
    restart_steam: Option<bool>,
) -> Result<(), String> {
    if control.busy.swap(true, Ordering::AcqRel) {
        return Err("Aguarde a operação atual terminar.".into());
    }

    let result =
        tokio::task::spawn_blocking(move || launch_game_inner(app, restart_steam.unwrap_or(false)))
            .await
            .map_err(|_| "Não foi possível iniciar o jogo.".to_string());
    control.busy.store(false, Ordering::Release);
    result?
}

fn launch_game_inner(app: AppHandle, restart_steam: bool) -> Result<(), String> {
    #[cfg(not(windows))]
    let _ = restart_steam;
    let settings = read_settings(&app)?;
    let no_steam_mode = settings.no_steam_mode.unwrap_or(true);
    let use_steam = settings.launch_via_steam.unwrap_or(false);
    let install_dir = if use_steam {
        game_process_search_dir(&app)?
    } else {
        selected_install_dir(&app)?
    };
    if use_steam {
        if !running_game_processes(&install_dir)?.is_empty() {
            return Err("O Project Zomboid já está em execução.".into());
        }
        normalize_active_mod_order(
            &user_mods_dir(&app)?,
            settings.auto_sort_mod_load_order.unwrap_or(true),
            &user_lua_dir(&app)?,
        )?;
        #[cfg(windows)]
        {
            let integrations = detect_launch_integrations(&install_dir);
            let enabled = integrations.enabled(&settings);
            prepare_steam_launch_options(
                &install_dir,
                integrations,
                enabled,
                no_steam_mode,
                restart_steam,
            )?;
        }
        return launch_via_steam(no_steam_mode);
    }

    if !is_game_install(&install_dir) {
        return Err("A instalação do jogo não foi encontrada. Instale o jogo novamente.".into());
    }
    if !running_game_processes(&install_dir)?.is_empty() {
        return Err("O Project Zomboid já está em execução.".into());
    }
    normalize_active_mod_order(
        &user_mods_dir(&app)?,
        settings.auto_sort_mod_load_order.unwrap_or(true),
        &user_lua_dir(&app)?,
    )?;

    let launch_script = selected_launch_script(&app)?;
    let (launch_file, working_dir) = if launch_script.is_file() {
        let working_dir = launch_script
            .parent()
            .ok_or_else(|| "Não foi possível acessar a pasta do arquivo escolhido.".to_string())?
            .to_path_buf();
        (launch_script, working_dir)
    } else {
        let fallback_executable = install_dir.join("ProjectZomboid64.exe");
        if !fallback_executable.is_file() {
            return Err(
                "O arquivo de inicialização escolhido não foi encontrado. Confira as configurações."
                    .into(),
            );
        }
        (fallback_executable, install_dir.clone())
    };

    let is_executable = launch_file
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"));
    let integrations = detect_launch_integrations(&install_dir);
    let enabled_integrations = integrations.enabled(&settings);
    let mut command = if is_executable {
        let mut command = Command::new(&launch_file);
        if no_steam_mode {
            command.arg("-nosteam");
        }
        command
    } else {
        let mut command = Command::new("cmd.exe");
        let command_args = pz_optimization_launch_command(
            &launch_file,
            no_steam_mode,
            integrations.zombie_buddy && enabled_integrations.zombie_buddy,
        )
        .unwrap_or_else(|| {
            if no_steam_mode {
                format!("\"{}\" -nosteam", normalized_path_string(&launch_file))
            } else {
                format!("\"{}\"", normalized_path_string(&launch_file))
            }
        });
        #[cfg(windows)]
        {
            command
                .args(["/D", "/S", "/C"])
                .raw_arg(format!("\"{command_args}\""));
        }
        #[cfg(not(windows))]
        command.args(["/D", "/C"]).arg(&launch_file);
        command
    };
    if integrations.pz_optimization && enabled_integrations.pz_optimization {
        let java_bin = normalized_path_string(&install_dir.join("jre64").join("bin"));
        let current_path = std::env::var_os("PATH").unwrap_or_default();
        let mut search_path = std::ffi::OsString::from(java_bin);
        search_path.push(";");
        search_path.push(current_path);
        command.env("PATH", search_path);
    }
    command.current_dir(&working_dir);
    #[cfg(windows)]
    command.creation_flags(0x08000000);

    command
        .spawn()
        .map_err(|_| "Não foi possível iniciar o jogo pelo arquivo configurado.".to_string())?;
    Ok(())
}

fn launch_via_steam(no_steam_mode: bool) -> Result<(), String> {
    #[cfg(not(windows))]
    let launch_url = if no_steam_mode {
        "steam://run/108600//-nosteam/"
    } else {
        "steam://rungameid/108600"
    };

    #[cfg(windows)]
    {
        let _ = no_steam_mode;
        let steam_dir = steam_install_dir()?;
        let mut command = Command::new(steam_dir.join("steam.exe"));
        command
            .args(["-applaunch", "108600"])
            .current_dir(steam_dir);
        command.creation_flags(0x08000000);
        command
            .spawn()
            .map_err(|_| "Não foi possível abrir o Project Zomboid pela Steam. Verifique se a Steam está instalada.".to_string())?;
        Ok(())
    }

    #[cfg(not(windows))]
    {
        Command::new("xdg-open")
            .arg(launch_url)
            .spawn()
            .map_err(|_| {
                "Não foi possível abrir o Project Zomboid pela Steam. Verifique se a Steam está instalada."
                    .to_string()
            })?;
        Ok(())
    }
}

fn detect_launch_integrations(install_dir: &Path) -> LaunchIntegrationDetection {
    LaunchIntegrationDetection {
        pz_optimization: install_dir.join("pzopt-launch.cmd").is_file()
            && install_dir
                .join("pzopt")
                .join("agent")
                .join("pzopt-agent.jar")
                .is_file(),
        zombie_buddy: install_dir.join("zbNative.dll").is_file()
            && install_dir.join("ZombieBuddy.jar").is_file(),
    }
}

async fn install_pz_optimization(
    app: &AppHandle,
    install_dir: &Path,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    let revision = game_revision(install_dir)?;
    let client = Client::builder()
        .user_agent("ProjectZomboidLauncher/1.0")
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|_| "Não foi possível iniciar a conexão com o GitHub.".to_string())?;
    let response = client
        .get(PZOPT_RELEASES_API_URL)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|_| {
            "Não foi possível conectar ao GitHub para localizar o PZ Optimization.".to_string()
        })?;
    if !response.status().is_success() {
        return Err(
            "O GitHub não conseguiu localizar uma versão compatível do PZ Optimization.".into(),
        );
    }
    let bytes = read_limited_response(
        response,
        MAX_GITHUB_RELEASES_RESPONSE_SIZE,
        "A lista de versões do PZ Optimization é grande demais.",
    )
    .await?;
    let mut releases: Vec<PzOptRelease> = serde_json::from_slice(&bytes)
        .map_err(|_| "O GitHub retornou uma lista de versões inválida.".to_string())?;
    releases.sort_by(|left, right| right.published_at.cmp(&left.published_at));
    let expected_asset = format!("pzopt-{revision}-classes.zip");
    let asset = releases
        .into_iter()
        .filter(|release| !release.draft && !release.prerelease)
        .flat_map(|release| release.assets)
        .find(|asset| asset.name.eq_ignore_ascii_case(&expected_asset))
        .ok_or_else(|| {
            format!(
                "Não há uma versão do PZ Optimization compatível com a revisão {revision} do jogo."
            )
        })?;
    if asset.size == 0 || asset.size > MAX_INTEGRATION_ARCHIVE_SIZE {
        return Err("O pacote do PZ Optimization tem um tamanho inesperado.".into());
    }

    let temp_dir = integration_temp_dir()?;
    let _temp_cleanup = RemoveDirectoryOnDrop(temp_dir.clone());
    let archive_path = temp_dir.join(&asset.name);
    download_integration_archive(
        app,
        &asset.browser_download_url,
        asset.size,
        &archive_path,
        MAX_INTEGRATION_ARCHIVE_SIZE,
        cancelled,
    )
    .await?;
    if archive_build_revision(&archive_path)? != revision {
        let _ = fs::remove_file(&archive_path);
        return Err(
            "O GitHub enviou uma versão do PZ Optimization incompatível com este jogo.".into(),
        );
    }

    let script_url = "https://raw.githubusercontent.com/xD3I/PZ_Optimization/master/install.ps1";
    let response = client.get(script_url).send().await.map_err(|_| {
        "Não foi possível baixar o instalador oficial do PZ Optimization.".to_string()
    })?;
    if !response.status().is_success() {
        return Err("Não foi possível baixar o instalador oficial do PZ Optimization.".into());
    }
    let script = read_limited_response(
        response,
        2 * 1024 * 1024,
        "O instalador do PZ Optimization é grande demais.",
    )
    .await?;
    let script_text = String::from_utf8(script)
        .map_err(|_| "O instalador do PZ Optimization retornou conteúdo inválido.".to_string())?;
    if !script_text.contains("pzopt-installed.txt")
        || !script_text.contains("Add-AgentArg")
        || !script_text.contains("Get-JarRevision")
    {
        return Err("O GitHub retornou um instalador inesperado do PZ Optimization.".into());
    }
    let script_path = temp_dir.join("pzopt-install.ps1");
    write_integration_powershell_script(
        &script_path,
        &script_text,
        "Não foi possível preparar o instalador do PZ Optimization.",
    )?;

    emit_progress(app, "installing", 0, 1);
    let install_dir = install_dir.to_path_buf();
    let result = tokio::task::spawn_blocking(move || {
        run_pzopt_installer(&script_path, &install_dir, &archive_path)
    })
    .await
    .map_err(|_| "O instalador do PZ Optimization foi interrompido.".to_string())?;
    result?;
    Ok(())
}

async fn install_zombie_buddy(
    app: &AppHandle,
    install_dir: &Path,
    settings: &Settings,
    cancelled: Arc<AtomicBool>,
) -> Result<(), String> {
    let temp_dir = integration_temp_dir()?;
    let _temp_cleanup = RemoveDirectoryOnDrop(temp_dir.clone());
    let archive_path = temp_dir.join("ZombieBuddy-package.zip");
    let source = google_drive_source_by_id(ZOMBIE_BUDDY_ARCHIVE_ID)?;
    download_drive_integration_archive(
        app,
        &source,
        &archive_path,
        MAX_INTEGRATION_ARCHIVE_SIZE,
        &cancelled,
    )
    .await?;
    if !hash_file(&archive_path)?.eq_ignore_ascii_case(ZOMBIE_BUDDY_ARCHIVE_SHA256) {
        let _ = fs::remove_file(&archive_path);
        return Err("O pacote do ZombieBuddy não passou na verificação de integridade.".into());
    }

    let extracted_dir = temp_dir.join("ZombieBuddy-extracted");
    let archive_for_extract = archive_path.clone();
    let extracted_for_extract = extracted_dir.clone();
    let app_for_extract = app.clone();
    let cancelled_for_extract = cancelled.clone();
    tokio::task::spawn_blocking(move || {
        extract_integration_archive(
            &app_for_extract,
            &archive_for_extract,
            &extracted_for_extract,
            &cancelled_for_extract,
        )
    })
    .await
    .map_err(|_| "Não foi possível preparar os arquivos do ZombieBuddy.".to_string())??;

    verify_zombie_buddy_package(&extracted_dir)?;
    let mods_dir = user_mods_dir(app)?;
    let active_ids = read_active_mod_ids(&mods_dir)?;
    let runtime_dir = extracted_dir.join("runtime");
    let target_dir = install_dir.to_path_buf();
    let patch_json = !settings.launch_via_steam.unwrap_or(false);
    let user_home = app
        .path()
        .home_dir()
        .map_err(|_| "Não foi possível localizar o perfil do usuário.".to_string())?;
    let runtime_for_install = runtime_dir.clone();
    let integration_script_dir = temp_dir.clone();
    tokio::task::spawn_blocking(move || {
        install_zombie_buddy_runtime(
            &integration_script_dir,
            &runtime_for_install,
            &target_dir,
            &user_home,
            patch_json,
        )
    })
    .await
    .map_err(|_| "Não foi possível instalar o runtime do ZombieBuddy.".to_string())??;

    let mod_source = extracted_dir.join("mods").join("ZombieBuddy");
    install_profile_mod(app, &mod_source, &mods_dir)?;
    let mut updated_ids = active_ids;
    if !updated_ids
        .iter()
        .any(|id| id.eq_ignore_ascii_case("ZombieBuddy"))
    {
        updated_ids.push("ZombieBuddy".to_string());
    }
    if settings.auto_sort_mod_load_order.unwrap_or(true) {
        updated_ids = order_active_mod_ids(&mods_dir, &user_lua_dir(app)?, &updated_ids);
    }
    update_active_mod_ids(&mods_dir, &updated_ids, false)?;
    emit_progress(app, "installing", 1, 1);
    Ok(())
}

fn integration_temp_dir() -> Result<PathBuf, String> {
    let directory = std::env::temp_dir()
        .join("pz-launcher-integrations")
        .join(format!(
            "{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
    fs::create_dir_all(&directory)
        .map_err(|_| "Não foi possível preparar a pasta temporária de instalação.".to_string())?;
    Ok(directory)
}

struct RemoveDirectoryOnDrop(PathBuf);

impl Drop for RemoveDirectoryOnDrop {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn game_revision(install_dir: &Path) -> Result<String, String> {
    let jar_path = install_dir.join("projectzomboid.jar");
    let file = File::open(jar_path)
        .map_err(|_| "Não foi possível ler a versão desta instalação do jogo.".to_string())?;
    let mut archive = ZipArchive::new(file)
        .map_err(|_| "O arquivo principal do jogo está inválido.".to_string())?;
    let mut version_class = archive
        .by_name("zombie/GitVersion.class")
        .map_err(|_| "Não foi possível localizar a revisão desta versão do jogo.".to_string())?;
    let mut bytes = Vec::new();
    version_class
        .read_to_end(&mut bytes)
        .map_err(|_| "Não foi possível ler a revisão desta versão do jogo.".to_string())?;
    let version = String::from_utf8_lossy(&bytes);
    Regex::new(r"(?i)\b[0-9a-f]{10}\b")
        .ok()
        .and_then(|regex| {
            regex
                .find(&version)
                .map(|matched| matched.as_str().to_ascii_lowercase())
        })
        .ok_or_else(|| "Não foi possível identificar a revisão desta versão do jogo.".into())
}

fn archive_build_revision(archive_path: &Path) -> Result<String, String> {
    let file = File::open(archive_path)
        .map_err(|_| "Não foi possível abrir o pacote do PZ Optimization.".to_string())?;
    let mut archive = ZipArchive::new(file)
        .map_err(|_| "O pacote do PZ Optimization está corrompido.".to_string())?;
    let mut build_info = archive
        .by_name("pzopt/build-info.properties")
        .map_err(|_| {
            "O pacote baixado não é uma versão reconhecida do PZ Optimization.".to_string()
        })?;
    let mut contents = String::new();
    build_info
        .read_to_string(&mut contents)
        .map_err(|_| "Não foi possível ler a versão do pacote do PZ Optimization.".to_string())?;
    Regex::new(r"(?m)^revision=(\S+)")
        .ok()
        .and_then(|regex| {
            regex
                .captures(&contents)
                .and_then(|captures| captures.get(1))
        })
        .map(|matched| matched.as_str().to_ascii_lowercase())
        .ok_or_else(|| "O pacote do PZ Optimization não informa a revisão do jogo.".into())
}

async fn download_integration_archive(
    app: &AppHandle,
    url: &str,
    expected_size: u64,
    destination: &Path,
    maximum_size: u64,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    let client = Client::builder()
        .user_agent("ProjectZomboidLauncher/1.0")
        .connect_timeout(Duration::from_secs(25))
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|_| "Não foi possível iniciar o download do complemento.".to_string())?;
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|_| "Não foi possível baixar os arquivos do complemento.".to_string())?;
    if !response.status().is_success() || is_html_response(&response) {
        return Err("O servidor não entregou o pacote do complemento.".into());
    }
    let content_length = response.content_length().unwrap_or(expected_size);
    if content_length > maximum_size || (expected_size > 0 && content_length != expected_size) {
        return Err("O pacote do complemento tem um tamanho inesperado.".into());
    }
    stream_integration_response(
        app,
        response,
        destination,
        content_length,
        maximum_size,
        cancelled,
    )
    .await
}

async fn download_drive_integration_archive(
    app: &AppHandle,
    source: &GoogleDriveSource,
    destination: &Path,
    maximum_size: u64,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    let client = Client::builder()
        .user_agent("ProjectZomboidLauncher/1.0")
        .connect_timeout(Duration::from_secs(25))
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|_| "Não foi possível iniciar o download do ZombieBuddy.".to_string())?;
    let response = google_drive_get(&client, source, None).await?;
    if !response.status().is_success() || is_html_response(&response) {
        return Err("O Google Drive não entregou o pacote do ZombieBuddy.".into());
    }
    let content_length = response.content_length().unwrap_or(0);
    if content_length > maximum_size {
        return Err("O pacote do ZombieBuddy excede o tamanho permitido.".into());
    }
    stream_integration_response(
        app,
        response,
        destination,
        content_length,
        maximum_size,
        cancelled,
    )
    .await
}

async fn stream_integration_response(
    app: &AppHandle,
    response: Response,
    destination: &Path,
    total: u64,
    maximum_size: u64,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    let mut file = AsyncOpenOptions::new()
        .create_new(true)
        .write(true)
        .open(destination)
        .await
        .map_err(|_| "Não foi possível gravar o pacote do complemento.".to_string())?;
    let mut received = 0u64;
    let mut last_update = Instant::now();
    let mut chunks = response.bytes_stream();
    loop {
        let next_chunk = tokio::select! {
            chunk = chunks.next() => chunk,
            _ = tokio::time::sleep(Duration::from_millis(150)) => {
                if cancelled.load(Ordering::Acquire) {
                    let _ = fs::remove_file(destination);
                    return Err("Instalação cancelada.".into());
                }
                continue;
            }
        };
        let Some(chunk) = next_chunk else {
            break;
        };
        if cancelled.load(Ordering::Acquire) {
            let _ = fs::remove_file(destination);
            return Err("Instalação cancelada.".into());
        }
        let chunk = chunk.map_err(|_| "O download do complemento foi interrompido.".to_string())?;
        received = received.saturating_add(chunk.len() as u64);
        if received > maximum_size || (total > 0 && received > total) {
            let _ = fs::remove_file(destination);
            return Err("O servidor enviou um pacote maior que o esperado.".into());
        }
        file.write_all(&chunk)
            .await
            .map_err(|_| "Não foi possível gravar o pacote do complemento.".to_string())?;
        if last_update.elapsed() >= Duration::from_millis(180) {
            emit_progress(app, "downloading", received, total.max(received));
            last_update = Instant::now();
        }
    }
    file.flush()
        .await
        .map_err(|_| "Não foi possível concluir o pacote do complemento.".to_string())?;
    if received == 0 || (total > 0 && received != total) {
        let _ = fs::remove_file(destination);
        return Err("O download do complemento ficou incompleto.".into());
    }
    emit_progress(app, "downloading", received, total.max(received));
    Ok(())
}

fn extract_integration_archive(
    app: &AppHandle,
    archive_path: &Path,
    destination: &Path,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    fs::create_dir_all(destination)
        .map_err(|_| "Não foi possível preparar os arquivos do ZombieBuddy.".to_string())?;
    let file = File::open(archive_path)
        .map_err(|_| "Não foi possível abrir o pacote do ZombieBuddy.".to_string())?;
    let mut archive = ZipArchive::new(file)
        .map_err(|_| "O pacote do ZombieBuddy está corrompido.".to_string())?;
    if archive.len() > 50_000 {
        return Err("O pacote do ZombieBuddy contém itens demais.".into());
    }
    let mut total = 0u64;
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|_| "O pacote do ZombieBuddy está corrompido.".to_string())?;
        total = total
            .checked_add(entry.size())
            .filter(|size| *size <= MAX_INTEGRATION_EXTRACTED_SIZE)
            .ok_or_else(|| "O conteúdo extraído do ZombieBuddy é grande demais.".to_string())?;
    }
    drop(archive);

    let file = File::open(archive_path)
        .map_err(|_| "Não foi possível abrir o pacote do ZombieBuddy.".to_string())?;
    let mut archive = ZipArchive::new(file)
        .map_err(|_| "O pacote do ZombieBuddy está corrompido.".to_string())?;
    let mut completed = 0u64;
    let mut buffer = vec![0u8; 128 * 1024];
    emit_progress(app, "extracting", 0, total.max(1));
    for index in 0..archive.len() {
        if cancelled.load(Ordering::Acquire) {
            return Err("Instalação cancelada.".into());
        }
        let mut entry = archive
            .by_index(index)
            .map_err(|_| "O pacote do ZombieBuddy está corrompido.".to_string())?;
        let relative = entry
            .enclosed_name()
            .ok_or_else(|| "O pacote do ZombieBuddy contém um caminho inválido.".to_string())?
            .to_path_buf();
        let path = destination.join(relative);
        if !path.starts_with(destination)
            || entry
                .unix_mode()
                .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            return Err("O pacote do ZombieBuddy contém um caminho não permitido.".into());
        }
        if entry.is_dir() {
            fs::create_dir_all(&path)
                .map_err(|_| "Não foi possível criar uma pasta do ZombieBuddy.".to_string())?;
            continue;
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|_| "Não foi possível criar uma pasta do ZombieBuddy.".to_string())?;
        }
        let mut output = File::create(&path)
            .map_err(|_| "Não foi possível extrair os arquivos do ZombieBuddy.".to_string())?;
        loop {
            if cancelled.load(Ordering::Acquire) {
                return Err("Instalação cancelada.".into());
            }
            let count = entry
                .read(&mut buffer)
                .map_err(|_| "O pacote do ZombieBuddy está corrompido.".to_string())?;
            if count == 0 {
                break;
            }
            output
                .write_all(&buffer[..count])
                .map_err(|_| "Não foi possível extrair os arquivos do ZombieBuddy.".to_string())?;
            completed = completed.saturating_add(count as u64);
        }
        if completed % (512 * 1024) < buffer.len() as u64 {
            emit_progress(app, "extracting", completed, total.max(1));
        }
    }
    emit_progress(app, "extracting", total, total.max(1));
    Ok(())
}

fn verify_zombie_buddy_package(directory: &Path) -> Result<(), String> {
    let manifest_path = directory.join("manifest.json");
    let manifest_bytes = fs::read(manifest_path)
        .map_err(|_| "O pacote do ZombieBuddy não contém o manifesto esperado.".to_string())?;
    let manifest: ZombieBuddyPackageManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|_| "O manifesto do ZombieBuddy está inválido.".to_string())?;
    if manifest.format != 1 {
        return Err("O pacote do ZombieBuddy usa um formato não compatível.".into());
    }
    let files = [
        ("zbNative.dll", manifest.runtime_files.zb_native_dll),
        ("ZombieBuddy.jar", manifest.runtime_files.zombie_buddy_jar),
    ];
    for (name, expected_hash) in files {
        if !is_sha256_hex(&expected_hash) {
            return Err("O manifesto do ZombieBuddy contém um hash inválido.".into());
        }
        let actual = hash_file(&directory.join("runtime").join(name))?;
        if !actual.eq_ignore_ascii_case(&expected_hash) {
            return Err(format!(
                "O arquivo {name} do ZombieBuddy não passou na verificação."
            ));
        }
    }
    let mod_info_path = directory
        .join("mods")
        .join("ZombieBuddy")
        .join("42")
        .join("mod.info");
    let mod_info = fs::read_to_string(mod_info_path)
        .map_err(|_| "O pacote não contém o mod ZombieBuddy para Build 42.".to_string())?;
    if !mod_info
        .lines()
        .any(|line| line.trim().eq_ignore_ascii_case("id=ZombieBuddy"))
    {
        return Err("O mod incluído no pacote não é uma versão válida do ZombieBuddy.".into());
    }
    Ok(())
}

fn install_zombie_buddy_runtime(
    temp_dir: &Path,
    runtime_dir: &Path,
    install_dir: &Path,
    user_home: &Path,
    patch_json: bool,
) -> Result<(), String> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let backup_dir = user_home
        .join("Zomboid")
        .join("launcher-backups")
        .join(format!("ZombieBuddy-{stamp}-{}", std::process::id()));
    let script_path = temp_dir.join("install-zombiebuddy.ps1");
    let patch_json = if patch_json { "$true" } else { "$false" };
    let script = format!(
        r#"$ErrorActionPreference = 'Stop'
$target = {target}
$source = {source}
$backup = {backup}
$patchJson = {patch_json}
$files = @('zbNative.dll', 'ZombieBuddy.jar')
$hadFiles = @{{}}
$jsonPath = Join-Path $target 'ProjectZomboid64.json'
$jsonBackup = Join-Path $backup 'ProjectZomboid64.json'
$jsonExisted = Test-Path -LiteralPath $jsonPath
try {{
    New-Item -ItemType Directory -Force -Path $backup | Out-Null
    foreach ($name in $files) {{
        $destination = Join-Path $target $name
        $sourceFile = Join-Path $source $name
        if (-not (Test-Path -LiteralPath $sourceFile -PathType Leaf)) {{ throw "Missing staged file: $name" }}
        $hadFiles[$name] = Test-Path -LiteralPath $destination
        if ($hadFiles[$name]) {{ Copy-Item -LiteralPath $destination -Destination (Join-Path $backup $name) -Force }}
        $temporary = Join-Path $target ('.pz-launcher-' + $name + '.tmp')
        Copy-Item -LiteralPath $sourceFile -Destination $temporary -Force
        Move-Item -LiteralPath $temporary -Destination $destination -Force
    }}
    if ($patchJson) {{
        if (-not $jsonExisted) {{ throw 'ProjectZomboid64.json was not found.' }}
        Copy-Item -LiteralPath $jsonPath -Destination $jsonBackup -Force
        $config = Get-Content -LiteralPath $jsonPath -Raw | ConvertFrom-Json
        $vmArgs = @($config.vmArgs)
        if (-not ($vmArgs | Where-Object {{ $_ -match '^-agentlib:zbNative(?:=|$)' }})) {{
            $config.vmArgs = @('-agentlib:zbNative') + $vmArgs
        }}
        $temporaryJson = Join-Path $target '.pz-launcher-ProjectZomboid64.json.tmp'
        $encoding = New-Object System.Text.UTF8Encoding($false)
        [System.IO.File]::WriteAllText($temporaryJson, ($config | ConvertTo-Json -Depth 100), $encoding)
        Move-Item -LiteralPath $temporaryJson -Destination $jsonPath -Force
    }}
}} catch {{
    foreach ($name in $files) {{
        $destination = Join-Path $target $name
        $saved = Join-Path $backup $name
        if (Test-Path -LiteralPath $saved -PathType Leaf) {{ Copy-Item -LiteralPath $saved -Destination $destination -Force }}
        elseif ($hadFiles.ContainsKey($name) -and -not $hadFiles[$name] -and (Test-Path -LiteralPath $destination)) {{ Remove-Item -LiteralPath $destination -Force }}
    }}
    if ($patchJson -and (Test-Path -LiteralPath $jsonBackup)) {{ Copy-Item -LiteralPath $jsonBackup -Destination $jsonPath -Force }}
    throw
}}
"#,
        target = powershell_single_quote(&normalized_path_string(install_dir)),
        source = powershell_single_quote(&normalized_path_string(runtime_dir)),
        backup = powershell_single_quote(&normalized_path_string(&backup_dir)),
    );
    write_integration_powershell_script(
        &script_path,
        &script,
        "Não foi possível preparar o instalador do ZombieBuddy.",
    )?;
    let elevated = !can_write_to_directory(install_dir);
    run_powershell_script(&script_path, &[], elevated)
}

fn install_profile_mod(app: &AppHandle, source: &Path, mods_dir: &Path) -> Result<(), String> {
    if !source.join("42").join("mod.info").is_file() {
        return Err("O pacote do ZombieBuddy não contém o mod Build 42.".into());
    }
    ensure_directory(mods_dir, "Não foi possível acessar a pasta de mods.")?;
    let destination = mods_dir.join("ZombieBuddy");
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temporary = mods_dir.join(format!(".pz-launcher-zombiebuddy-{stamp}.tmp"));
    let previous = mods_dir.join(format!(".pz-launcher-zombiebuddy-{stamp}.old"));
    copy_directory_tree(source, &temporary)?;

    let existing = match fs::symlink_metadata(&destination) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            let _ = fs::remove_dir_all(&temporary);
            return Err("A pasta local do ZombieBuddy não é uma pasta válida.".into());
        }
        Ok(_) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => {
            let _ = fs::remove_dir_all(&temporary);
            return Err("Não foi possível acessar a instalação local do ZombieBuddy.".into());
        }
    };
    if existing {
        let home = app
            .path()
            .home_dir()
            .map_err(|_| "Não foi possível localizar o perfil do usuário.".to_string())?;
        let backup_root = home
            .join("Zomboid")
            .join("launcher-backups")
            .join(format!("ZombieBuddy-mod-{stamp}"));
        copy_directory_tree(&destination, &backup_root)?;
        if fs::rename(&destination, &previous).is_err() {
            let _ = fs::remove_dir_all(&temporary);
            return Err("Não foi possível substituir a versão local do ZombieBuddy.".into());
        }
    }
    if fs::rename(&temporary, &destination).is_err() {
        if existing {
            let _ = fs::rename(&previous, &destination);
        }
        let _ = fs::remove_dir_all(&temporary);
        return Err("Não foi possível instalar o mod ZombieBuddy na pasta do perfil.".into());
    }
    if existing {
        let _ = fs::remove_dir_all(&previous);
    }
    Ok(())
}

fn copy_directory_tree(source: &Path, destination: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(source)
        .map_err(|_| "Não foi possível acessar os arquivos do mod ZombieBuddy.".to_string())?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err("A pasta do mod ZombieBuddy não é válida.".into());
    }
    fs::create_dir_all(destination)
        .map_err(|_| "Não foi possível criar a pasta do mod ZombieBuddy.".to_string())?;
    for entry in fs::read_dir(source)
        .map_err(|_| "Não foi possível ler os arquivos do mod ZombieBuddy.".to_string())?
    {
        let entry = entry
            .map_err(|_| "Não foi possível ler os arquivos do mod ZombieBuddy.".to_string())?;
        let metadata = entry
            .file_type()
            .map_err(|_| "Não foi possível verificar um arquivo do mod ZombieBuddy.".to_string())?;
        let target = destination.join(entry.file_name());
        if metadata.is_symlink() {
            return Err("O mod ZombieBuddy contém um atalho que não pode ser instalado.".into());
        }
        if metadata.is_dir() {
            copy_directory_tree(&entry.path(), &target)?;
        } else if metadata.is_file() {
            fs::copy(entry.path(), &target).map_err(|_| {
                "Não foi possível copiar um arquivo do mod ZombieBuddy.".to_string()
            })?;
        }
    }
    Ok(())
}

fn powershell_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn write_integration_powershell_script(
    path: &Path,
    script: &str,
    error: &str,
) -> Result<(), String> {
    let script = script.strip_prefix('\u{feff}').unwrap_or(script);
    let mut contents = Vec::with_capacity(script.len() + 3);
    contents.extend_from_slice(&[0xef, 0xbb, 0xbf]);
    contents.extend_from_slice(script.as_bytes());
    fs::write(path, contents).map_err(|_| error.to_string())
}

fn can_write_to_directory(directory: &Path) -> bool {
    let path = directory.join(format!(
        ".pz-launcher-permission-{}-{}.tmp",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
    {
        Ok(file) => {
            drop(file);
            fs::remove_file(path).is_ok()
        }
        Err(_) => false,
    }
}

fn run_pzopt_installer(
    script_path: &Path,
    install_dir: &Path,
    archive_path: &Path,
) -> Result<(), String> {
    let args = vec![
        "-Dir".to_string(),
        normalized_path_string(install_dir),
        "-Zip".to_string(),
        normalized_path_string(archive_path),
    ];
    run_powershell_script(script_path, &args, !can_write_to_directory(install_dir))
}

fn run_powershell_script(
    script_path: &Path,
    script_args: &[String],
    elevated: bool,
) -> Result<(), String> {
    let mut command = Command::new("powershell.exe");
    command
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(script_path);
    if !elevated {
        command.args(script_args);
        #[cfg(windows)]
        command.creation_flags(0x08000000);
        let output = command
            .output()
            .map_err(|_| "Não foi possível iniciar o instalador do complemento.".to_string())?;
        if output.status.success() {
            return Ok(());
        }
        let details = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if details.is_empty() {
            "O instalador do complemento não conseguiu concluir a instalação.".into()
        } else {
            format!("O instalador do complemento não conseguiu concluir a instalação: {details}")
        });
    }

    let mut argument_line = format!(
        "-NoProfile -ExecutionPolicy Bypass -File \"{}\"",
        normalized_path_string(script_path).replace('"', "\"\"")
    );
    for argument in script_args {
        argument_line.push_str(&format!(" \"{}\"", argument.replace('"', "\"\"")));
    }
    let wrapper = format!(
        "$p = Start-Process -FilePath 'powershell.exe' -Verb RunAs -Wait -PassThru -WindowStyle Hidden -ArgumentList {}; exit $p.ExitCode",
        powershell_single_quote(&argument_line)
    );
    let mut command = Command::new("powershell.exe");
    command.args(["-NoProfile", "-NonInteractive", "-Command", &wrapper]);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    let output = command.output().map_err(|_| {
        "Não foi possível solicitar permissão para instalar o complemento.".to_string()
    })?;
    if output.status.success() {
        return Ok(());
    }
    let details = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Err(if details.is_empty() {
        "A instalação foi cancelada ou o Windows não concedeu permissão.".into()
    } else {
        format!("A instalação foi cancelada ou o Windows não concedeu permissão: {details}")
    })
}

#[cfg(windows)]
fn prepare_steam_launch_options(
    install_dir: &Path,
    integrations: LaunchIntegrationDetection,
    enabled: LaunchIntegrationPreferences,
    no_steam_mode: bool,
    restart_steam: bool,
) -> Result<(), String> {
    let config_path = steam_local_config_path()?;
    let config = fs::read_to_string(&config_path)
        .map_err(|_| "Não foi possível ler as opções de inicialização da Steam.".to_string())?;
    let current = vdf_launch_options(&config)?;
    let desired =
        compose_steam_launch_options(&current, install_dir, integrations, enabled, no_steam_mode)?;
    if current == desired {
        return Ok(());
    }
    if steam_client_is_running()? {
        if !restart_steam {
            return Err("steamRestartRequired".into());
        }
        shutdown_steam_for_launch_options()?;
    }
    // Steam flushes its cached settings on exit, so read the file again after shutdown.
    let config = fs::read_to_string(&config_path)
        .map_err(|_| "Não foi possível ler as opções de inicialização da Steam.".to_string())?;
    let current = vdf_launch_options(&config)?;
    let desired =
        compose_steam_launch_options(&current, install_dir, integrations, enabled, no_steam_mode)?;
    let updated = set_vdf_launch_options(&config, &desired)?;
    if steam_client_is_running()? {
        return Err("A Steam foi reaberta antes de salvar as opções. Tente novamente.".into());
    }
    replace_local_config(&config_path, updated.as_bytes())?;
    let saved = fs::read_to_string(&config_path)
        .map_err(|_| "Não foi possível ler as opções de inicialização da Steam.".to_string())?;
    if vdf_launch_options(&saved)? != desired {
        return Err("Não foi possível atualizar as opções de inicialização da Steam.".into());
    }
    Ok(())
}

#[cfg(windows)]
fn shutdown_steam_for_launch_options() -> Result<(), String> {
    Command::new(steam_install_dir()?.join("steam.exe"))
        .arg("-shutdown")
        .creation_flags(0x08000000)
        .spawn()
        .map_err(|_| "Não foi possível fechar a Steam. Feche-a e tente novamente.".to_string())?;
    let deadline = Instant::now() + Duration::from_secs(30);
    while steam_client_is_running()? {
        if Instant::now() >= deadline {
            return Err("A Steam não terminou de fechar. Feche-a e tente novamente.".into());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Ok(())
}

#[cfg(windows)]
fn compose_steam_launch_options(
    current: &str,
    install_dir: &Path,
    integrations: LaunchIntegrationDetection,
    enabled: LaunchIntegrationPreferences,
    no_steam_mode: bool,
) -> Result<String, String> {
    let without_pzopt = remove_pzopt_launch_wrapper(current)?;
    let without_zombie_buddy = remove_zombie_buddy_launch_options(&without_pzopt);
    let mut options = remove_no_steam_launch_option(&without_zombie_buddy);
    if enabled.pz_optimization && integrations.pz_optimization {
        let tokens = command_line_tokens(&options);
        if let Some(command_index) = tokens
            .iter()
            .position(|token| token.value.eq_ignore_ascii_case("%command%"))
        {
            if command_index != 0 {
                return Err("As opções de inicialização do Project Zomboid têm um wrapper personalizado que não pode ser combinado automaticamente com o PZOpt.".into());
            }
            options = options[tokens[command_index].end..].trim().to_string();
        }

        let windows_dir = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let conhost = windows_dir.join("System32").join("conhost.exe");
        let pzopt = install_dir.join("pzopt-launch.cmd");
        options = format!(
            "{} --headless {} %command%{}",
            quote_windows_path(&conhost),
            quote_windows_path(&pzopt),
            if options.is_empty() {
                String::new()
            } else {
                format!(" {options}")
            }
        );
    }

    if enabled.zombie_buddy && integrations.zombie_buddy {
        if !options.is_empty() {
            options.push(' ');
        }
        options.push_str("-agentlib:zbNative --");
    }
    if no_steam_mode {
        if !options.is_empty() {
            options.push(' ');
        }
        options.push_str("-nosteam");
    }
    Ok(options)
}

#[cfg(windows)]
fn quote_windows_path(path: &Path) -> String {
    format!("\"{}\"", normalized_path_string(path))
}

#[cfg(windows)]
fn remove_pzopt_launch_wrapper(options: &str) -> Result<String, String> {
    let tokens = command_line_tokens(options);
    let Some(pzopt_index) = tokens.iter().position(|token| {
        token
            .value
            .to_ascii_lowercase()
            .ends_with("pzopt-launch.cmd")
    }) else {
        return Ok(options.trim().to_string());
    };

    let is_managed_wrapper = pzopt_index == 2
        && tokens[0]
            .value
            .to_ascii_lowercase()
            .ends_with("conhost.exe")
        && tokens[1].value.eq_ignore_ascii_case("--headless")
        && tokens
            .get(3)
            .is_some_and(|token| token.value.eq_ignore_ascii_case("%command%"));
    if !is_managed_wrapper {
        return Err("As opções de inicialização do Project Zomboid têm um wrapper personalizado que o launcher não pode alterar com segurança.".into());
    }

    Ok(options[tokens[3].end..].trim().to_string())
}

#[cfg(windows)]
fn remove_zombie_buddy_launch_options(options: &str) -> String {
    let tokens = command_line_tokens(options);
    let mut removed = vec![false; tokens.len()];
    for (index, token) in tokens.iter().enumerate() {
        let value = token.value.to_ascii_lowercase();
        if value == "-agentlib:zbnative" || value.starts_with("-agentlib:zbnative=") {
            removed[index] = true;
            if tokens.get(index + 1).is_some_and(|next| next.value == "--") {
                removed[index + 1] = true;
            }
        }
    }

    tokens
        .iter()
        .enumerate()
        .filter(|(index, _)| !removed[*index])
        .map(|(_, token)| &options[token.start..token.end])
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(windows)]
fn remove_no_steam_launch_option(options: &str) -> String {
    command_line_tokens(options)
        .into_iter()
        .filter(|token| !token.value.eq_ignore_ascii_case("-nosteam"))
        .map(|token| options[token.start..token.end].to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(windows)]
struct CommandLineToken {
    value: String,
    start: usize,
    end: usize,
}

#[cfg(windows)]
fn command_line_tokens(value: &str) -> Vec<CommandLineToken> {
    let mut tokens = Vec::new();
    let mut start = None;
    let mut token = String::new();
    let mut quoted = false;

    for (index, character) in value.char_indices() {
        if character == '"' {
            if start.is_none() {
                start = Some(index);
            }
            quoted = !quoted;
        } else if character.is_whitespace() && !quoted {
            if let Some(token_start) = start.take() {
                tokens.push(CommandLineToken {
                    value: std::mem::take(&mut token),
                    start: token_start,
                    end: index,
                });
            }
        } else {
            if start.is_none() {
                start = Some(index);
            }
            token.push(character);
        }
    }

    if let Some(token_start) = start {
        tokens.push(CommandLineToken {
            value: token,
            start: token_start,
            end: value.len(),
        });
    }
    tokens
}

#[cfg(windows)]
fn steam_app_launch_options_block(input: &str) -> Result<(usize, usize), String> {
    let apps_pattern = Regex::new(r#"(?im)^[ \t]*"apps"\s*\{"#)
        .map_err(|_| "A configuração local da Steam está inválida.".to_string())?;
    let Some(apps_match) = apps_pattern.find(input) else {
        return Err("A configuração local da Steam não tem a estrutura esperada.".into());
    };
    let apps_open = apps_match.end() - 1;
    let apps_close = vdf_block_end(input, apps_open)?;
    let app_pattern = Regex::new(r#"(?im)^[ \t]*"108600"\s*\{"#)
        .map_err(|_| "A configuração local da Steam está inválida.".to_string())?;
    let app_search_start = apps_open + 1;
    let Some(app_match) = app_pattern.find(&input[app_search_start..apps_close]) else {
        return Err("A configuração local da Steam não tem a estrutura esperada.".into());
    };
    let app_open = app_search_start + app_match.end() - 1;
    let app_close = vdf_block_end(input, app_open)?;
    Ok((app_open, app_close))
}

#[cfg(windows)]
fn vdf_block_end(input: &str, opening_brace: usize) -> Result<usize, String> {
    let mut depth = 0usize;
    let mut quoted = false;
    let mut escaped = false;
    let mut comment = false;

    for (offset, character) in input[opening_brace..].char_indices() {
        let index = opening_brace + offset;
        if comment {
            if character == '\n' {
                comment = false;
            }
            continue;
        }
        if quoted {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == '"' {
                quoted = false;
            }
            continue;
        }
        if input[index..].starts_with("//") {
            comment = true;
        } else {
            match character {
                '"' => quoted = true,
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(index);
                    }
                }
                _ => {}
            }
        }
    }

    Err("A configuração local da Steam está inválida.".into())
}

#[cfg(windows)]
fn vdf_launch_options(input: &str) -> Result<String, String> {
    let (app_open, app_close) = steam_app_launch_options_block(input)?;
    let body = &input[app_open + 1..app_close];
    let pattern = Regex::new(r#"(?im)^[ \t]*"LaunchOptions"[ \t]*"((?:\\.|[^"\\])*)""#)
        .map_err(|_| "A configuração local da Steam está inválida.".to_string())?;
    Ok(pattern
        .captures(body)
        .and_then(|captures| captures.get(1))
        .map(|value| decode_vdf_string(value.as_str()))
        .unwrap_or_default())
}

#[cfg(windows)]
fn set_vdf_launch_options(input: &str, value: &str) -> Result<String, String> {
    let (app_open, app_close) = steam_app_launch_options_block(input)?;
    let body = &input[app_open + 1..app_close];
    let pattern = Regex::new(r#"(?im)^([ \t]*"LaunchOptions"[ \t]*)"((?:\\.|[^"\\])*)""#)
        .map_err(|_| "A configuração local da Steam está inválida.".to_string())?;
    let encoded_value = format!("\"{}\"", escape_vdf_string(value));

    if let Some(captures) = pattern.captures(body) {
        let full_match = captures.get(0).unwrap();
        let key_prefix = captures.get(1).unwrap();
        let mut updated = input.to_string();
        updated.replace_range(
            app_open + 1 + full_match.start()..app_open + 1 + full_match.end(),
            &format!("{}{}", key_prefix.as_str(), encoded_value),
        );
        return Ok(updated);
    }
    if value.is_empty() {
        return Ok(input.to_string());
    }

    let newline = if input.contains("\r\n") { "\r\n" } else { "\n" };
    let line_start = input[..app_close]
        .rfind('\n')
        .map_or(app_close, |position| position + 1);
    let closing_line = &input[line_start..app_close];
    let closing_indent = closing_line
        .chars()
        .take_while(|character| matches!(character, ' ' | '\t'))
        .collect::<String>();
    let child_indent = format!("{}\t", closing_indent);
    let mut updated = input.to_string();

    if closing_line.trim().is_empty() {
        updated.insert_str(
            line_start,
            &format!(
                "{}\"LaunchOptions\"\t{}{}",
                child_indent, encoded_value, newline
            ),
        );
    } else {
        updated.insert_str(
            app_close,
            &format!(
                "{}{}\"LaunchOptions\"\t{}{}{}",
                newline, child_indent, encoded_value, newline, closing_indent
            ),
        );
    }
    Ok(updated)
}

#[cfg(windows)]
fn escape_vdf_string(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

#[cfg(windows)]
fn decode_vdf_string(value: &str) -> String {
    let mut decoded = String::new();
    let mut characters = value.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            decoded.push(character);
            continue;
        }
        match characters.next() {
            Some(next @ ('"' | '\\')) => decoded.push(next),
            Some('n') => decoded.push('\n'),
            Some('t') => decoded.push('\t'),
            Some(other) => {
                decoded.push('\\');
                decoded.push(other);
            }
            None => decoded.push('\\'),
        }
    }
    decoded
}
#[cfg(windows)]
fn replace_local_config(path: &Path, contents: &[u8]) -> Result<(), String> {
    let suffix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temporary = path.with_file_name(format!("localconfig.vdf.pz-launcher-{suffix}.tmp"));
    let backup = path.with_file_name(format!("localconfig.vdf.pz-launcher-{suffix}.bak"));
    fs::write(&temporary, contents).map_err(|_| {
        "Não foi possível preparar as opções de inicialização da Steam.".to_string()
    })?;
    if fs::rename(path, &backup).is_err() {
        let _ = fs::remove_file(&temporary);
        return Err("Não foi possível atualizar as opções de inicialização da Steam.".into());
    }
    if fs::rename(&temporary, path).is_err() {
        let _ = fs::rename(&backup, path);
        let _ = fs::remove_file(&temporary);
        return Err("Não foi possível substituir as opções de inicialização da Steam.".into());
    }
    let _ = fs::remove_file(backup);
    Ok(())
}

#[cfg(windows)]
fn steam_local_config_path() -> Result<PathBuf, String> {
    let root = steam_install_dir()?;
    let login_users = root.join("config").join("loginusers.vdf");
    let login_text = fs::read_to_string(&login_users)
        .map_err(|_| "Não foi possível identificar a conta ativa da Steam.".to_string())?;
    let active_account = if steam_client_is_running()? {
        active_steam_account_id()
    } else {
        None
    };
    let account = active_account
        .or_else(|| most_recent_steam_account_id(&login_text))
        .or_else(|| single_steam_account_id(&root));
    let account = account
        .ok_or_else(|| "Não foi possível identificar a conta ativa da Steam.".to_string())?;
    let path = root
        .join("userdata")
        .join(account)
        .join("config")
        .join("localconfig.vdf");
    if !path.is_file() {
        return Err(
            "Não foi possível encontrar as configurações locais da conta ativa da Steam.".into(),
        );
    }
    Ok(path)
}

#[cfg(windows)]
fn steam_install_dir() -> Result<PathBuf, String> {
    let registry_path = registry_string_value(r"HKCU\Software\Valve\Steam", "SteamPath")
        .or_else(|| registry_string_value(r"HKCU\Software\Valve\Steam", "InstallPath"))
        .or_else(|| registry_string_value(r"HKCU\Software\Wow6432Node\Valve\Steam", "InstallPath"));
    let mut candidates = registry_path
        .map(PathBuf::from)
        .into_iter()
        .collect::<Vec<_>>();
    if let Some(program_files) = std::env::var_os("ProgramFiles(x86)") {
        candidates.push(PathBuf::from(program_files).join("Steam"));
    }
    if let Some(program_files) = std::env::var_os("ProgramFiles") {
        candidates.push(PathBuf::from(program_files).join("Steam"));
    }
    candidates
        .into_iter()
        .find(|candidate| candidate.join("steam.exe").is_file())
        .ok_or_else(|| "Não foi possível localizar a instalação da Steam.".into())
}

#[cfg(windows)]
fn steam_game_install_dir() -> Option<PathBuf> {
    let steam_root = steam_install_dir().ok()?;
    let install_dir_regex = Regex::new(r#"(?m)^\s*"installdir"\s+"([^"]+)""#).ok()?;
    steam_library_roots(&steam_root)
        .into_iter()
        .find_map(|library| {
            let manifest = library.join("steamapps").join("appmanifest_108600.acf");
            let manifest_text = fs::read_to_string(manifest).ok()?;
            let install_dir = install_dir_regex.captures(&manifest_text)?.get(1)?.as_str();
            let path = library.join("steamapps").join("common").join(install_dir);
            is_game_install(&path).then(|| normalize_windows_path(&path))
        })
}

#[cfg(windows)]
fn steam_library_roots(steam_root: &Path) -> Vec<PathBuf> {
    let library_file = steam_root.join("steamapps").join("libraryfolders.vdf");
    let library_text = fs::read_to_string(library_file).unwrap_or_default();
    let path_regex = Regex::new(r#"(?m)^\s*"path"\s+"((?:\\.|[^"])*)""#);
    let mut libraries = vec![steam_root.to_path_buf()];
    if let Ok(path_regex) = path_regex {
        libraries.extend(
            path_regex
                .captures_iter(&library_text)
                .filter_map(|capture| {
                    capture
                        .get(1)
                        .map(|path| PathBuf::from(decode_vdf_string(path.as_str())))
                }),
        );
    }

    let mut seen = HashSet::new();
    libraries
        .into_iter()
        .filter_map(|path| {
            let canonical = fs::canonicalize(path).ok()?;
            let key = canonical.to_string_lossy().to_ascii_lowercase();
            seen.insert(key).then_some(canonical)
        })
        .collect()
}

fn workshop_library_roots(app: &AppHandle) -> Result<Vec<PathBuf>, String> {
    #[cfg(windows)]
    {
        let mut roots = Vec::new();
        if let Ok(steam_root) = steam_install_dir() {
            roots.extend(steam_library_roots(&steam_root));
        }
        if let Some(game_dir) = read_settings(app)?.steam_install_dir.map(PathBuf::from) {
            if let Some(library_root) = steam_library_root_from_game_dir(&game_dir) {
                if library_root.is_dir() {
                    roots.push(
                        fs::canonicalize(library_root).map_err(|_| {
                            "Não foi possível acessar a biblioteca Steam.".to_string()
                        })?,
                    );
                }
            }
        }

        let mut seen = HashSet::new();
        let roots = roots
            .into_iter()
            .filter(|root| root.is_dir())
            .filter(|root| seen.insert(root.to_string_lossy().to_ascii_lowercase()))
            .collect::<Vec<_>>();
        if roots.is_empty() {
            return Err("Não foi possível localizar a instalação da Steam.".into());
        }
        Ok(roots)
    }

    #[cfg(not(windows))]
    {
        let _ = app;
        Err("A lista do Workshop está disponível apenas no Windows.".into())
    }
}

#[cfg(windows)]
fn steam_library_root_from_game_dir(game_dir: &Path) -> Option<PathBuf> {
    game_dir.ancestors().find_map(|ancestor| {
        let common = ancestor.file_name()?.to_str()?;
        let steamapps = ancestor.parent()?.file_name()?.to_str()?;
        if common.eq_ignore_ascii_case("common") && steamapps.eq_ignore_ascii_case("steamapps") {
            ancestor.parent()?.parent().map(Path::to_path_buf)
        } else {
            None
        }
    })
}

fn steam_game_install_dir_for_settings(settings: &Settings) -> Option<PathBuf> {
    if !settings.launch_via_steam.unwrap_or(false) {
        return None;
    }

    #[cfg(windows)]
    {
        if let Some(path) = &settings.steam_install_dir {
            let path = PathBuf::from(path);
            return is_game_install(&path).then_some(path);
        }
        return steam_game_install_dir();
    }

    #[cfg(not(windows))]
    None
}

fn game_process_search_dir(app: &AppHandle) -> Result<PathBuf, String> {
    #[cfg(windows)]
    {
        let settings = read_settings(app)?;
        if settings.launch_via_steam.unwrap_or(false) {
            return steam_game_install_dir_for_settings(&settings).ok_or_else(|| {
                "Não foi possível localizar a instalação do Project Zomboid na Steam. Escolha a pasta nas configurações.".into()
            });
        }
    }
    selected_install_dir(app)
}

#[cfg(windows)]
fn registry_string_value(key: &str, name: &str) -> Option<String> {
    let output = Command::new("reg.exe")
        .args(["query", key, "/v", name])
        .creation_flags(0x08000000)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find_map(|line| {
            let marker = line.find("REG_SZ")?;
            let value = line[marker + "REG_SZ".len()..].trim();
            (!value.is_empty()).then(|| value.to_string())
        })
}

#[cfg(windows)]
fn most_recent_steam_account_id(input: &str) -> Option<String> {
    let account_pattern =
        Regex::new(r#"(?is)"(?P<steam_id>\d{17})"\s*\{(?P<body>[^{}]*)\}"#).ok()?;
    let timestamp_pattern = Regex::new(r#"(?i)"timestamp"\s*"(?P<timestamp>\d+)""#).ok()?;
    let most_recent_pattern = Regex::new(r#"(?i)"MostRecent"\s*"1""#).ok()?;
    let mut selected = None;

    for account in account_pattern.captures_iter(input) {
        let steam_id = account.name("steam_id")?.as_str().parse::<u64>().ok()?;
        let body = account.name("body")?.as_str();
        if most_recent_pattern.is_match(body) {
            return steam_id_to_account_id(steam_id);
        }
        let timestamp = timestamp_pattern
            .captures(body)
            .and_then(|capture| capture.name("timestamp"))
            .and_then(|capture| capture.as_str().parse::<u64>().ok())
            .unwrap_or_default();
        if selected.is_none_or(|(_, selected_timestamp)| timestamp > selected_timestamp) {
            selected = Some((steam_id, timestamp));
        }
    }

    selected.and_then(|(steam_id, _)| steam_id_to_account_id(steam_id))
}

#[cfg(windows)]
fn steam_id_to_account_id(steam_id: u64) -> Option<String> {
    steam_id
        .checked_sub(76_561_197_960_265_728)
        .filter(|account_id| *account_id > 0)
        .map(|account_id| account_id.to_string())
}

#[cfg(windows)]
fn active_steam_account_id() -> Option<String> {
    let output = Command::new("reg.exe")
        .args([
            "query",
            r"HKCU\Software\Valve\Steam\ActiveProcess",
            "/v",
            "ActiveUser",
        ])
        .creation_flags(0x08000000)
        .output()
        .ok()?;
    let value = String::from_utf8_lossy(&output.stdout)
        .lines()
        .find_map(|line| {
            let marker = line.find("REG_DWORD")?;
            Some(line[marker + "REG_DWORD".len()..].trim().to_string())
        })?;
    u32::from_str_radix(value.strip_prefix("0x").unwrap_or(&value), 16)
        .ok()
        .filter(|account_id| *account_id > 0)
        .map(|account_id| account_id.to_string())
}

#[cfg(windows)]
fn single_steam_account_id(root: &Path) -> Option<String> {
    let mut accounts = fs::read_dir(root.join("userdata"))
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let account = entry.file_name().to_string_lossy().into_owned();
            account
                .parse::<u32>()
                .ok()
                .filter(|account_id| *account_id > 0)
                .filter(|_| {
                    entry
                        .path()
                        .join("config")
                        .join("localconfig.vdf")
                        .is_file()
                })
                .map(|_| account)
        });
    let account = accounts.next()?;
    accounts.next().is_none().then_some(account)
}

#[cfg(windows)]
fn steam_client_is_running() -> Result<bool, String> {
    let output = Command::new("tasklist.exe")
        .args(["/FI", "IMAGENAME eq steam.exe", "/NH"])
        .creation_flags(0x08000000)
        .output()
        .map_err(|_| "Não foi possível verificar se a Steam está aberta.".to_string())?;
    if !output.status.success() {
        return Err("Não foi possível verificar se a Steam está aberta.".into());
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .to_ascii_lowercase()
        .contains("steam.exe"))
}

fn pz_optimization_launch_command(
    launch_file: &Path,
    no_steam_mode: bool,
    zombie_buddy_enabled: bool,
) -> Option<String> {
    let script = fs::read_to_string(launch_file).ok()?;
    let commands = script
        .lines()
        .map(str::trim)
        .filter(|line| {
            !line.is_empty()
                && !line.starts_with("::")
                && !line.to_ascii_lowercase().starts_with("rem ")
                && !line.eq_ignore_ascii_case("@echo off")
        })
        .collect::<Vec<_>>();
    let [line] = commands.as_slice() else {
        return None;
    };
    let line_lowercase = line.to_ascii_lowercase();
    if !line_lowercase.contains("pzopt-launch.cmd")
        || !line_lowercase.contains("projectzomboid64.exe")
        || !line_lowercase.contains("--")
    {
        return None;
    }

    let script_dir = normalized_path_string(launch_file.parent()?);
    let script_dir = format!("{}\\", script_dir.trim_end_matches(['\\', '/']));
    let mut command = line.replace("%~dp0", &script_dir);
    let optimization_wrapper = launch_file.parent()?.join("pzopt-launch.cmd");
    if !optimization_wrapper.is_file() {
        let wrapper_argument = format!("\"{}\" ", normalized_path_string(&optimization_wrapper));
        command = command.replacen(&wrapper_argument, "", 1);
    }
    let zombie_buddy_argument = Regex::new(r"(?i)\s+-agentlib:zbNative(?:=\S+)?").ok()?;
    let has_zombie_buddy_argument = zombie_buddy_argument.is_match(&command);
    command = zombie_buddy_argument.replace_all(&command, "").into_owned();
    let ends_with_no_steam = command
        .trim_end()
        .to_ascii_lowercase()
        .ends_with("-nosteam");
    if ends_with_no_steam {
        let end = command.trim_end().len() - "-nosteam".len();
        command.truncate(end);
        command.truncate(command.trim_end().len());
    }
    if has_zombie_buddy_argument {
        let trimmed = command.trim_end();
        if let Some(without_marker) = trimmed.strip_suffix("--") {
            command = without_marker.trim_end().to_string();
        }
    }
    if zombie_buddy_enabled {
        command.push_str(" -agentlib:zbNative --");
    }
    if no_steam_mode {
        command.push_str(" -nosteam");
    }
    Some(command)
}

fn sync_game_json_launch_args(install_dir: &Path, settings: &Settings) -> Result<(), String> {
    let detected = detect_launch_integrations(install_dir);
    let enabled = detected.enabled(settings);
    let update_pzopt = detected.pz_optimization;
    let update_zombie_buddy = detected.zombie_buddy;
    if !update_pzopt && !update_zombie_buddy {
        return Ok(());
    }
    let patch_pzopt = update_pzopt;
    let patch_zombie_buddy = update_zombie_buddy;
    let enable_pzopt = enabled.pz_optimization;
    let enable_zombie_buddy = enabled.zombie_buddy && !settings.launch_via_steam.unwrap_or(false);
    let json_path = install_dir.join("ProjectZomboid64.json");
    if !json_path.is_file() {
        return Err("Não foi possível localizar as opções de inicialização do jogo.".into());
    }
    let current_json = fs::read(&json_path)
        .map_err(|_| "Não foi possível ler as opções de inicialização do jogo.".to_string())?;
    let current_config: serde_json::Value = serde_json::from_slice(&current_json)
        .map_err(|_| "As opções de inicialização do jogo estão inválidas.".to_string())?;
    let vm_args = current_config
        .get("vmArgs")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| {
            "As opções de inicialização do jogo não têm uma lista vmArgs válida.".to_string()
        })?;
    let has_pzopt = vm_args.iter().any(|argument| {
        argument.as_str().is_some_and(|value| {
            value.eq_ignore_ascii_case("-javaagent:pzopt/agent/pzopt-agent.jar")
        })
    });
    let has_zombie_buddy = vm_args.iter().any(|argument| {
        argument
            .as_str()
            .is_some_and(|value| value.to_ascii_lowercase().starts_with("-agentlib:zbnative"))
    });
    if (!update_pzopt || has_pzopt == enable_pzopt)
        && (!update_zombie_buddy || has_zombie_buddy == enable_zombie_buddy)
    {
        return Ok(());
    }
    let temp_dir = integration_temp_dir()?;
    let _temp_cleanup = RemoveDirectoryOnDrop(temp_dir.clone());
    let script_path = temp_dir.join("sync-game-launch-options.ps1");
    let script = format!(
        r#"$ErrorActionPreference = 'Stop'
$path = {path}
$config = Get-Content -LiteralPath $path -Raw | ConvertFrom-Json
$vmArgs = @($config.vmArgs)
if ({patch_pzopt}) {{
    $vmArgs = @($vmArgs | Where-Object {{ $_ -ine '-javaagent:pzopt/agent/pzopt-agent.jar' }})
    if ({enable_pzopt}) {{ $vmArgs = @('-javaagent:pzopt/agent/pzopt-agent.jar') + $vmArgs }}
}}
if ({patch_zombie_buddy}) {{
    $vmArgs = @($vmArgs | Where-Object {{ $_ -notmatch '^-agentlib:zbNative(?:=|$)' }})
    if ({enable_zombie_buddy}) {{ $vmArgs = @('-agentlib:zbNative') + $vmArgs }}
}}
$config.vmArgs = $vmArgs
$temporary = $path + '.pz-launcher.tmp'
$encoding = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText($temporary, ($config | ConvertTo-Json -Depth 100), $encoding)
Move-Item -LiteralPath $temporary -Destination $path -Force
"#,
        path = powershell_single_quote(&normalized_path_string(&json_path)),
        patch_pzopt = if patch_pzopt { "$true" } else { "$false" },
        patch_zombie_buddy = if patch_zombie_buddy {
            "$true"
        } else {
            "$false"
        },
        enable_pzopt = if enable_pzopt { "$true" } else { "$false" },
        enable_zombie_buddy = if enable_zombie_buddy {
            "$true"
        } else {
            "$false"
        },
    );
    write_integration_powershell_script(
        &script_path,
        &script,
        "Não foi possível preparar as opções de inicialização.",
    )?;
    run_powershell_script(&script_path, &[], !can_write_to_directory(install_dir))
}

fn status_for(app: &AppHandle, busy: bool) -> Result<LauncherStatus, String> {
    let install_dir = selected_install_dir(app)?;
    Ok(LauncherStatus {
        installed: is_game_install(&install_dir),
        install_dir: normalized_path_string(&install_dir),
        busy,
    })
}

fn selected_install_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let settings = read_settings(app)?;
    if let Some(path) = settings.install_dir {
        return Ok(normalize_windows_path(Path::new(&path)));
    }

    let home = app
        .path()
        .home_dir()
        .map_err(|_| "Não foi possível encontrar o perfil do usuário.".to_string())?;
    Ok(home.join("Games").join("ProjectZomboid"))
}

fn selected_launch_install_dir(settings: &Settings, local_install_dir: &Path) -> Option<PathBuf> {
    if settings.launch_via_steam.unwrap_or(false) {
        steam_game_install_dir_for_settings(settings)
    } else {
        Some(normalize_windows_path(local_install_dir))
    }
}

fn same_normalized_path(left: &str, right: &Path) -> bool {
    normalize_windows_path(Path::new(left))
        .to_string_lossy()
        .eq_ignore_ascii_case(&normalized_path_string(right))
}

fn launch_install_dir_from_settings(
    app: &AppHandle,
    settings: &Settings,
) -> Result<PathBuf, String> {
    let local_install_dir = selected_install_dir(app)?;
    selected_launch_install_dir(settings, &local_install_dir).ok_or_else(|| {
        "Não foi possível localizar a instalação do jogo selecionada nas configurações.".into()
    })
}

fn user_mods_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let settings = read_settings(app)?;
    if let Some(path) = settings.mods_dir {
        let path = PathBuf::from(path);
        if !path.is_absolute() || path.file_name().is_none() {
            return Err("A pasta de mods configurada não é válida.".into());
        }
        return Ok(path);
    }

    let home = app
        .path()
        .home_dir()
        .map_err(|_| "Não foi possível encontrar o perfil do usuário.".to_string())?;
    Ok(home.join("Zomboid").join("mods"))
}

fn ensure_server_favorite(database_path: &Path) -> Result<(), String> {
    let database_existed = database_path.exists();
    let mut connection = Connection::open(database_path).map_err(|_| {
        "Não foi possível atualizar o servidor favorito do Project Zomboid.".to_string()
    })?;
    connection
        .busy_timeout(Duration::from_secs(5))
        .map_err(|_| {
            "Não foi possível atualizar o servidor favorito do Project Zomboid.".to_string()
        })?;
    let schema_complete: bool = connection
        .query_row(
            "SELECT count(*) = 2 FROM sqlite_master
             WHERE type = 'table' AND name IN ('server', 'account')",
            [],
            |row| row.get(0),
        )
        .map_err(|_| {
            "Não foi possível atualizar o servidor favorito do Project Zomboid.".to_string()
        })?;
    if database_existed && !schema_complete {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let backup_path =
            database_path.with_extension(format!("db.pz-launcher-schema-{timestamp}.bak"));
        // SQLite also includes committed data still held in a WAL file in this backup.
        connection
            .execute("VACUUM INTO ?1", params![backup_path.to_string_lossy()])
            .map_err(|_| {
                "Não foi possível atualizar o servidor favorito do Project Zomboid.".to_string()
            })?;
    }

    let transaction = connection.transaction().map_err(|_| {
        "Não foi possível atualizar o servidor favorito do Project Zomboid.".to_string()
    })?;
    transaction
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS server (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                ip TEXT NOT NULL,
                port INTEGER NOT NULL,
                serverPassword TEXT,
                description TEXT,
                mods TEXT,
                icon BLOB,
                banner BLOB,
                panelBackground BLOB,
                screenBackground BLOB,
                lastOnline TEXT,
                lastDataUpdate TEXT
            );
            CREATE TABLE IF NOT EXISTS account (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                serverId INTEGER NOT NULL,
                playerFirstAndLastName TEXT,
                username TEXT NOT NULL,
                password TEXT,
                isSavePassword INTEGER DEFAULT 0,
                isUseSteamRelay INTEGER DEFAULT 0,
                authType INTEGER DEFAULT 1,
                icon BLOB,
                timePlayed INTEGER DEFAULT 0,
                lastLogon TEXT,
                FOREIGN KEY (serverId) REFERENCES server (id)
            );",
        )
        .map_err(|_| {
            "Não foi possível atualizar o servidor favorito do Project Zomboid.".to_string()
        })?;

    transaction
        .execute(
            "INSERT INTO server (name, ip, port, serverPassword)
             SELECT ?1, ?2, ?3, ?4
             WHERE NOT EXISTS (
                 SELECT 1 FROM server
                 WHERE lower(trim(ip)) = lower(?2) AND port = ?3
             )",
            params![
                COMMUNITY_SERVER_NAME,
                COMMUNITY_SERVER_HOST,
                COMMUNITY_SERVER_PORT,
                COMMUNITY_SERVER_PASSWORD
            ],
        )
        .map_err(|_| {
            "Não foi possível atualizar o servidor favorito do Project Zomboid.".to_string()
        })?;
    transaction.commit().map_err(|_| {
        "Não foi possível atualizar o servidor favorito do Project Zomboid.".to_string()
    })
}

fn ensure_community_server(home_dir: &Path) -> Result<(), String> {
    let database_dir = home_dir.join("Zomboid").join("db");
    fs::create_dir_all(&database_dir).map_err(|_| {
        "Não foi possível atualizar o servidor favorito do Project Zomboid.".to_string()
    })?;

    for database_name in ["ServerList.db", "ServerListSteam.db"] {
        ensure_server_favorite(&database_dir.join(database_name))?;
    }

    Ok(())
}

#[tauri::command]
fn ensure_community_server_for_user(app: AppHandle) -> Result<(), String> {
    let home_dir = app
        .path()
        .home_dir()
        .map_err(|_| "Não foi possível encontrar o perfil do usuário.".to_string())?;
    ensure_community_server(&home_dir)
}

fn selected_launch_script(app: &AppHandle) -> Result<PathBuf, String> {
    let settings = read_settings(app)?;
    if let Some(path) = settings.launch_script {
        return Ok(normalize_windows_path(Path::new(&path)));
    }

    Ok(selected_install_dir(app)?.join("Start-PZ-NoSteam.cmd"))
}

fn validate_mods_dir(path: &str) -> Result<String, String> {
    let path = normalize_windows_path(Path::new(path));
    if !path.is_absolute() || path.file_name().is_none() {
        return Err("Escolha uma pasta de mods válida.".into());
    }

    let metadata = fs::symlink_metadata(&path).map_err(|_| {
        "A pasta de mods escolhida não existe ou não pode ser acessada.".to_string()
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err("Escolha uma pasta de mods válida.".into());
    }

    Ok(normalized_path_string(&path))
}

fn validate_launch_script(path: &str) -> Result<String, String> {
    let path = normalize_windows_path(Path::new(path));
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !path.is_absolute() || !matches!(extension.as_str(), "cmd" | "bat" | "exe") {
        return Err("Escolha um arquivo .exe, .cmd ou .bat válido.".into());
    }

    let metadata = fs::symlink_metadata(&path)
        .map_err(|_| "O arquivo escolhido não existe ou não pode ser acessado.".to_string())?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err("Escolha um arquivo .exe, .cmd ou .bat válido.".into());
    }

    Ok(normalized_path_string(&path))
}

fn validate_google_drive_url(value: &str) -> Result<String, String> {
    google_drive_file_id(value)?;
    Ok(value.trim().to_string())
}

fn validate_google_drive_folder_url(value: &str) -> Result<String, String> {
    let folder_id = google_drive_folder_id(value)?;
    Ok(format!(
        "https://drive.google.com/drive/folders/{folder_id}"
    ))
}

fn google_drive_file_id(value: &str) -> Result<String, String> {
    let url = Url::parse(value.trim())
        .map_err(|_| "Informe um link válido de compartilhamento do Google Drive.".to_string())?;
    if url.scheme() != "https"
        || !matches!(
            url.host_str(),
            Some("drive.google.com" | "drive.usercontent.google.com")
        )
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return Err("Use um link HTTPS de arquivo do Google Drive.".into());
    }

    let query_id = url
        .query_pairs()
        .find(|(key, _)| key == "id")
        .map(|(_, value)| value.into_owned());
    let path_id = url.path_segments().and_then(|segments| {
        let segments = segments.collect::<Vec<_>>();
        segments
            .windows(2)
            .find(|pair| pair[0] == "d")
            .map(|pair| pair[1].to_string())
    });
    let file_id = query_id.or(path_id).ok_or_else(|| {
        "O link do Google Drive não contém o identificador do arquivo.".to_string()
    })?;

    if !(10..=128).contains(&file_id.len())
        || !file_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err("O identificador do arquivo no link do Google Drive é inválido.".into());
    }

    Ok(file_id)
}

fn google_drive_folder_id(value: &str) -> Result<String, String> {
    let url = Url::parse(value.trim())
        .map_err(|_| "Informe um link válido para a pasta pública do Google Drive.".to_string())?;
    if url.scheme() != "https"
        || url.host_str() != Some("drive.google.com")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return Err("Use um link HTTPS de pasta do Google Drive.".into());
    }
    let folder_id = url
        .path_segments()
        .and_then(|segments| {
            segments
                .collect::<Vec<_>>()
                .windows(2)
                .find(|pair| pair[0] == "folders")
                .map(|pair| pair[1].to_string())
        })
        .ok_or_else(|| "O link do Google Drive não contém o identificador da pasta.".to_string())?;
    if !(10..=128).contains(&folder_id.len())
        || !folder_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err("O identificador da pasta no link do Google Drive é inválido.".into());
    }
    Ok(folder_id)
}

fn game_archive_source(app: &AppHandle) -> Result<GoogleDriveSource, String> {
    let settings = read_settings(app)?;
    google_drive_source(
        settings
            .game_archive_url
            .as_deref()
            .unwrap_or(DRIVE_DOWNLOAD_URL),
    )
}

fn mods_drive_folder_id(app: &AppHandle) -> Result<String, String> {
    let settings = read_settings(app)?;
    settings
        .mods_folder_url
        .as_deref()
        .map(google_drive_folder_id)
        .unwrap_or_else(|| Ok(MODS_DRIVE_FOLDER_ID.to_string()))
}

fn google_drive_source(value: &str) -> Result<GoogleDriveSource, String> {
    let file_id = google_drive_file_id(value)?;
    google_drive_source_by_id(&file_id)
}

fn google_drive_source_by_id(file_id: &str) -> Result<GoogleDriveSource, String> {
    let mut download_url = Url::parse("https://drive.usercontent.google.com/download")
        .map_err(|_| "Não foi possível preparar o link do Google Drive.".to_string())?;
    download_url
        .query_pairs_mut()
        .append_pair("id", file_id)
        .append_pair("export", "download");
    Ok(GoogleDriveSource {
        file_id: file_id.to_string(),
        download_url,
    })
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

fn normalize_windows_path(path: &Path) -> PathBuf {
    let value = path.as_os_str().to_string_lossy();
    let unc_prefix = r"\\?\UNC\";
    if value
        .get(..unc_prefix.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(unc_prefix))
    {
        return PathBuf::from(format!(r"\\{}", &value[unc_prefix.len()..]));
    }

    let extended_prefix = r"\\?\";
    if let Some(path_without_prefix) = value.get(extended_prefix.len()..).filter(|_| {
        value
            .get(..extended_prefix.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(extended_prefix))
    }) {
        let bytes = path_without_prefix.as_bytes();
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'\\' | b'/')
        {
            return PathBuf::from(path_without_prefix);
        }
    }

    path.to_path_buf()
}

fn normalized_path_string(path: &Path) -> String {
    normalize_windows_path(path).to_string_lossy().into_owned()
}

fn normalize_settings_paths(settings: &mut Settings) -> bool {
    let mut changed = false;
    for value in [
        &mut settings.install_dir,
        &mut settings.steam_install_dir,
        &mut settings.mods_dir,
        &mut settings.launch_script,
    ] {
        if let Some(path) = value {
            let normalized = normalized_path_string(Path::new(path));
            if *path != normalized {
                *path = normalized;
                changed = true;
            }
        }
    }
    changed
}

fn read_settings(app: &AppHandle) -> Result<Settings, String> {
    let path = settings_path(app)?;
    let mut settings = if path.exists() {
        let bytes = fs::read(&path)
            .map_err(|_| "Não foi possível ler as configurações do launcher.".to_string())?;
        serde_json::from_slice(&bytes)
            .map_err(|_| "As configurações do launcher estão inválidas.".to_string())?
    } else {
        Settings::default()
    };
    let mut settings_changed = normalize_settings_paths(&mut settings);

    let installer_language_path = path.with_file_name("installer-language.txt");
    if let Ok(installer_language) = fs::read_to_string(&installer_language_path) {
        let installer_language = installer_language.trim();
        if matches!(installer_language, "en" | "pt-BR")
            && settings.language.as_deref() != Some(installer_language)
        {
            settings.language = Some(installer_language.to_string());
            settings_changed = true;
        }
        let _ = fs::remove_file(installer_language_path);
    }

    if settings_changed {
        write_settings(app, &settings)?;
    }

    Ok(settings)
}

fn write_settings(app: &AppHandle, settings: &Settings) -> Result<(), String> {
    let path = settings_path(app)?;
    let mut settings = settings.clone();
    normalize_settings_paths(&mut settings);
    let bytes = serde_json::to_vec_pretty(&settings)
        .map_err(|_| "Não foi possível salvar as configurações do launcher.".to_string())?;
    let temporary_path = path.with_file_name(format!(
        ".launcher-settings-{}-{}.tmp",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    fs::write(&temporary_path, bytes)
        .map_err(|_| "Não foi possível salvar as configurações do launcher.".to_string())?;
    if fs::rename(&temporary_path, &path).is_err() {
        let _ = fs::remove_file(temporary_path);
        return Err("Não foi possível salvar as configurações do launcher.".into());
    }
    Ok(())
}

fn update_active_mods(
    mods_dir: &Path,
    lua_dir: &Path,
    package_mods: &[ModInstallSummary],
    append: bool,
    sort_mods: bool,
) -> Result<usize, String> {
    let package_ids = package_mods
        .iter()
        .flat_map(|mod_info| {
            if mod_info.active_mod_ids.is_empty() {
                vec![mod_info.id.clone()]
            } else {
                mod_info.active_mod_ids.clone()
            }
        })
        .collect::<Vec<_>>();
    let mut mod_ids = if append {
        read_active_mod_ids(mods_dir)?
    } else {
        Vec::new()
    };
    let mut seen = mod_ids
        .iter()
        .map(|id| id.to_ascii_lowercase())
        .collect::<HashSet<_>>();
    for id in package_ids {
        if seen.insert(id.to_ascii_lowercase()) {
            mod_ids.push(id);
        }
    }
    let mod_ids = if sort_mods {
        order_active_mod_ids(mods_dir, lua_dir, &mod_ids)
    } else {
        mod_ids
    };
    update_active_mod_ids(mods_dir, &mod_ids, false)
}

fn same_mod_ids(left: &[String], right: &[String]) -> bool {
    left.len() == right.len()
        && left.iter().all(|id| {
            right
                .iter()
                .any(|candidate| candidate.eq_ignore_ascii_case(id))
        })
}

fn update_active_mod_ids(
    mods_dir: &Path,
    mod_ids: &[String],
    append: bool,
) -> Result<usize, String> {
    let path = mods_dir.join("default.txt");
    let contents = if path.exists() {
        fs::read_to_string(&path)
            .map_err(|_| "Não foi possível ler a lista ativa de mods do jogo.".to_string())?
    } else {
        "VERSION = 1,\n\nmods\n{\n}\n\nmaps\n{\n}\n".to_string()
    };
    let updated = replace_active_mod_ids(&contents, mod_ids, append)?;
    let temporary_path = path.with_file_name(format!(
        ".pz-launcher-default-{}-{}.tmp",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    fs::write(&temporary_path, updated.0.as_bytes())
        .map_err(|_| "Não foi possível salvar a lista ativa de mods do jogo.".to_string())?;
    if fs::rename(&temporary_path, &path).is_err() {
        let _ = fs::remove_file(temporary_path);
        return Err("Não foi possível salvar a lista ativa de mods do jogo.".into());
    }
    Ok(updated.1)
}

fn read_active_mod_ids(mods_dir: &Path) -> Result<Vec<String>, String> {
    let path = mods_dir.join("default.txt");
    if !path.exists() {
        return Ok(Vec::new());
    }
    let contents = fs::read_to_string(path)
        .map_err(|_| "Não foi possível ler a lista ativa de mods do jogo.".to_string())?;
    active_mod_ids_from_contents(&contents)
}

fn normalize_active_mod_order(
    mods_dir: &Path,
    sort_mods: bool,
    lua_dir: &Path,
) -> Result<(), String> {
    if !sort_mods || !mods_dir.join("default.txt").is_file() {
        return Ok(());
    }
    let current = read_active_mod_ids(mods_dir)?;
    let ordered = order_active_mod_ids(mods_dir, lua_dir, &current);
    if current != ordered {
        update_active_mod_ids(mods_dir, &ordered, false)?;
    }
    Ok(())
}

fn activate_package_mods(
    settings: &Settings,
    mods_dir: &Path,
    lua_dir: &Path,
    package_mods: &[ModInstallSummary],
) -> (bool, usize, Option<String>) {
    if !settings.auto_activate_package_mods.unwrap_or(true) {
        return (false, 0, None);
    }
    if let Err(error) = ensure_directory(mods_dir, "Não foi possível acessar a pasta de mods.") {
        return (false, 0, Some(error));
    }
    match update_active_mods(
        mods_dir,
        lua_dir,
        package_mods,
        settings.append_package_mods.unwrap_or(false),
        settings.auto_sort_mod_load_order.unwrap_or(true),
    ) {
        Ok(count) => (true, count, None),
        Err(error) => (false, 0, Some(error)),
    }
}

fn replace_active_mod_ids(
    contents: &str,
    mod_ids: &[String],
    append: bool,
) -> Result<(String, usize), String> {
    let lines = contents.split_inclusive('\n').collect::<Vec<_>>();
    let (opening, closing) = active_mod_section_bounds(&lines)?;
    let body = &lines[opening + 1..closing];

    let mut active_ids = Vec::new();
    let mut seen = HashSet::new();
    if append {
        for line in body {
            if let Some(id) = active_mod_id(line) {
                add_active_mod(&mut active_ids, &mut seen, id)?;
            }
        }
    }
    for id in mod_ids {
        add_active_mod(&mut active_ids, &mut seen, id)?;
    }

    render_active_mod_ids(contents, &lines, opening, closing, body, active_ids)
}

fn active_mod_ids_from_contents(contents: &str) -> Result<Vec<String>, String> {
    let lines = contents.split_inclusive('\n').collect::<Vec<_>>();
    let (opening, closing) = active_mod_section_bounds(&lines)?;
    let mut active_ids = Vec::new();
    let mut seen = HashSet::new();
    for line in &lines[opening + 1..closing] {
        if let Some(id) = active_mod_id(line) {
            add_active_mod(&mut active_ids, &mut seen, id)?;
        }
    }
    Ok(active_ids)
}

fn active_mod_section_bounds(lines: &[&str]) -> Result<(usize, usize), String> {
    let mods_section = lines
        .iter()
        .position(|line| line.trim() == "mods")
        .ok_or_else(|| "A lista ativa de mods do jogo tem um formato inválido.".to_string())?;
    let opening = (mods_section + 1..lines.len())
        .find(|index| lines[*index].trim() == "{")
        .ok_or_else(|| "A lista ativa de mods do jogo tem um formato inválido.".to_string())?;

    let mut depth = 0_i32;
    let mut closing = None;
    for (index, line) in lines.iter().enumerate().skip(opening) {
        depth += line.matches('{').count() as i32;
        depth -= line.matches('}').count() as i32;
        if depth == 0 {
            closing = Some(index);
            break;
        }
    }
    let closing = closing
        .ok_or_else(|| "A lista ativa de mods do jogo tem um formato inválido.".to_string())?;
    Ok((opening, closing))
}

fn render_active_mod_ids(
    contents: &str,
    lines: &[&str],
    opening: usize,
    closing: usize,
    body: &[&str],
    active_ids: Vec<String>,
) -> Result<(String, usize), String> {
    let newline = if contents.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let indent = body
        .iter()
        .find(|line| active_mod_id(line).is_some())
        .map(|line| line.len() - line.trim_start().len())
        .unwrap_or(4);
    let entries = active_ids
        .iter()
        .map(|id| format!("{}mod = {id},", " ".repeat(indent)))
        .collect::<Vec<_>>();
    let entries = entries
        .iter()
        .map(|entry| format!("{entry}{newline}"))
        .collect::<String>();

    let mut updated = lines[..=opening].concat();
    updated.push_str(&entries);
    for line in body {
        if active_mod_id(line).is_none() {
            updated.push_str(line);
        }
    }
    updated.push_str(&lines[closing..].concat());
    Ok((updated, active_ids.len()))
}

const MLOS_CATEGORY_ORDER: &[&str] = &[
    "coreRequirement",
    "tweaks",
    "resource",
    "map",
    "vehicle",
    "code",
    "clothes",
    "ui",
    "other",
    "translation",
    "undefined",
];

fn order_active_mod_ids(mods_dir: &Path, lua_dir: &Path, mod_ids: &[String]) -> Vec<String> {
    if mod_ids.len() < 2 {
        return mod_ids.to_vec();
    }

    let mut info_by_id = read_active_mod_sort_infos(mods_dir, mod_ids);
    let mut infos = mod_ids
        .iter()
        .map(|id| {
            info_by_id
                .remove(&normalize_mod_order_id(id))
                .unwrap_or_else(|| ActiveModOrderInfo {
                    id: id.clone(),
                    name: id.clone(),
                    category: "undefined".into(),
                    ..ActiveModOrderInfo::default()
                })
        })
        .collect::<Vec<_>>();

    for (reference, rule) in read_mod_sorting_rules(lua_dir) {
        let Some(index) = mod_id_reference_index(mod_ids, &reference) else {
            continue;
        };
        let info = &mut infos[index];
        let mut after = rule.after;
        extend_unique_mod_ids(&mut after, &info.rules.after);
        info.rules.after = after;
        let mut before = rule.before;
        extend_unique_mod_ids(&mut before, &info.rules.before);
        info.rules.before = before;
        if rule.load_first.is_some() {
            info.rules.load_first = rule.load_first;
        }
        if rule.load_last.is_some() {
            info.rules.load_last = rule.load_last;
        }
        if rule.category.is_some() {
            info.rules.category = rule.category;
        }
    }

    let game_language = read_game_language(lua_dir);
    for info in &mut infos {
        if info.has_metadata && mlos_category_rank(&info.category) == MLOS_CATEGORY_ORDER.len() - 1
        {
            info.category = infer_mlos_category(info, &game_language);
        }
        if let Some(category) = &info.rules.category {
            info.category = category.clone();
        }
    }

    for source_index in 0..infos.len() {
        let source_id = infos[source_index].id.clone();
        let before = infos[source_index].rules.before.clone();
        for reference in before {
            let Some(target_index) = mod_id_reference_index(mod_ids, &reference) else {
                continue;
            };
            extend_unique_mod_ids(
                &mut infos[target_index].rules.after,
                std::slice::from_ref(&source_id),
            );
        }
    }

    let mut initial_order = (0..infos.len()).collect::<Vec<_>>();
    initial_order.sort_by(|left, right| compare_active_mod_order(*left, *right, &infos));

    let mut dependencies = vec![Vec::new(); infos.len()];
    for index in 0..infos.len() {
        let mut required = infos[index].rules.require.clone();
        extend_unique_mod_ids(&mut required, &infos[index].rules.after);
        for reference in required {
            if let Some(dependency) = mod_id_reference_index(mod_ids, &reference) {
                add_active_mod_dependency(&mut dependencies[index], dependency);
            }
        }
    }
    for index in 0..infos.len() {
        for reference in &infos[index].rules.before {
            if let Some(target) = mod_id_reference_index(mod_ids, reference) {
                add_active_mod_dependency(&mut dependencies[target], index);
            }
        }
    }

    let ordered_indices = topological_active_mod_order(&dependencies, &initial_order);

    ordered_indices
        .into_iter()
        .map(|index| mod_ids[index].clone())
        .collect()
}

fn compare_active_mod_order(
    left_index: usize,
    right_index: usize,
    infos: &[ActiveModOrderInfo],
) -> std::cmp::Ordering {
    let left = &infos[left_index];
    let right = &infos[right_index];
    let preorder = |id: &str| match id {
        "ModManager" => Some(1),
        "ModManagerServer" => Some(2),
        "modoptions" => Some(3),
        _ => None,
    };
    let left_preorder = preorder(&left.id);
    let right_preorder = preorder(&right.id);
    if left_preorder.is_some() != right_preorder.is_some() {
        return right_preorder.is_some().cmp(&left_preorder.is_some());
    }
    if let (Some(left), Some(right)) = (left_preorder, right_preorder) {
        if left != right {
            return left.cmp(&right);
        }
    }

    let left_first = left.rules.load_first.unwrap_or_default();
    let right_first = right.rules.load_first.unwrap_or_default();
    if left_first != right_first
        && (left_first == ModLoadPlacement::On || right_first == ModLoadPlacement::On)
    {
        return load_placement_rank(left_first).cmp(&load_placement_rank(right_first));
    }

    let left_last = left.rules.load_last.unwrap_or_default();
    let right_last = right.rules.load_last.unwrap_or_default();
    if left_last != right_last
        && (left_last == ModLoadPlacement::On || right_last == ModLoadPlacement::On)
    {
        return load_placement_rank(right_last).cmp(&load_placement_rank(left_last));
    }

    let category_order =
        mlos_category_rank(&left.category).cmp(&mlos_category_rank(&right.category));
    if category_order != std::cmp::Ordering::Equal {
        return category_order;
    }
    let first_order = load_placement_rank(left_first).cmp(&load_placement_rank(right_first));
    if first_order != std::cmp::Ordering::Equal {
        return first_order;
    }
    let last_order = load_placement_rank(right_last).cmp(&load_placement_rank(left_last));
    if last_order != std::cmp::Ordering::Equal {
        return last_order;
    }
    if !left.has_metadata && !right.has_metadata {
        return left_index.cmp(&right_index);
    }

    left.id
        .to_ascii_lowercase()
        .cmp(&right.id.to_ascii_lowercase())
        .then_with(|| left_index.cmp(&right_index))
}

fn add_active_mod_dependency(dependencies: &mut Vec<usize>, dependency: usize) {
    if !dependencies.contains(&dependency) {
        dependencies.push(dependency);
    }
}

fn topological_active_mod_order(dependencies: &[Vec<usize>], base_order: &[usize]) -> Vec<usize> {
    let components = strongly_connected_active_mods(dependencies, base_order);
    let mut component_for = vec![0; dependencies.len()];
    for (component_index, members) in components.iter().enumerate() {
        for member in members {
            component_for[*member] = component_index;
        }
    }

    let mut component_dependencies = vec![Vec::new(); components.len()];
    for (component_index, members) in components.iter().enumerate() {
        for member in members {
            for dependency in &dependencies[*member] {
                let dependency_component = component_for[*dependency];
                if dependency_component != component_index
                    && !component_dependencies[component_index].contains(&dependency_component)
                {
                    component_dependencies[component_index].push(dependency_component);
                }
            }
        }
    }

    let mut component_order = Vec::with_capacity(components.len());
    for node in base_order {
        let component = component_for[*node];
        if !component_order.contains(&component) {
            component_order.push(component);
        }
    }

    let mut state = vec![0; components.len()];
    let mut ordered = Vec::with_capacity(dependencies.len());
    for component in component_order {
        visit_active_mod_component(
            component,
            &components,
            &component_dependencies,
            &mut state,
            &mut ordered,
        );
    }
    ordered
}

fn visit_active_mod_component(
    component: usize,
    components: &[Vec<usize>],
    dependencies: &[Vec<usize>],
    state: &mut [u8],
    ordered: &mut Vec<usize>,
) {
    if state[component] != 0 {
        return;
    }
    state[component] = 1;
    for dependency in &dependencies[component] {
        visit_active_mod_component(*dependency, components, dependencies, state, ordered);
    }
    state[component] = 2;
    ordered.extend_from_slice(&components[component]);
}

fn strongly_connected_active_mods(
    dependencies: &[Vec<usize>],
    node_order: &[usize],
) -> Vec<Vec<usize>> {
    let mut next_index = 0;
    let mut indices = vec![None; dependencies.len()];
    let mut low_links = vec![0; dependencies.len()];
    let mut on_stack = vec![false; dependencies.len()];
    let mut stack = Vec::with_capacity(dependencies.len());
    let mut components = Vec::with_capacity(dependencies.len());

    for node in node_order {
        if indices[*node].is_none() {
            connect_active_mod(
                *node,
                dependencies,
                &mut next_index,
                &mut indices,
                &mut low_links,
                &mut on_stack,
                &mut stack,
                &mut components,
            );
        }
    }
    components
}

fn connect_active_mod(
    node: usize,
    dependencies: &[Vec<usize>],
    next_index: &mut usize,
    indices: &mut [Option<usize>],
    low_links: &mut [usize],
    on_stack: &mut [bool],
    stack: &mut Vec<usize>,
    components: &mut Vec<Vec<usize>>,
) {
    let index = *next_index;
    *next_index += 1;
    indices[node] = Some(index);
    low_links[node] = index;
    stack.push(node);
    on_stack[node] = true;

    for dependency in dependencies[node].iter().copied() {
        if indices[dependency].is_none() {
            connect_active_mod(
                dependency,
                dependencies,
                next_index,
                indices,
                low_links,
                on_stack,
                stack,
                components,
            );
            low_links[node] = low_links[node].min(low_links[dependency]);
        } else if on_stack[dependency] {
            low_links[node] = low_links[node].min(indices[dependency].unwrap_or_default());
        }
    }

    if low_links[node] == index {
        let mut component = Vec::new();
        loop {
            let member = stack.pop().expect("active mod stack cannot be empty");
            on_stack[member] = false;
            component.push(member);
            if member == node {
                break;
            }
        }
        component.sort_unstable();
        components.push(component);
    }
}

fn read_active_mod_sort_infos(
    mods_dir: &Path,
    active_mod_ids: &[String],
) -> HashMap<String, ActiveModOrderInfo> {
    let Ok(root) = fs::canonicalize(mods_dir) else {
        return HashMap::new();
    };
    let Ok(entries) = fs::read_dir(&root) else {
        return HashMap::new();
    };
    let mut mod_dirs = entries
        .flatten()
        .filter_map(|entry| {
            let file_type = entry.file_type().ok()?;
            file_type.is_dir().then_some(entry.path())
        })
        .collect::<Vec<_>>();
    mod_dirs.sort_by_key(|path| {
        path.file_name()
            .map(|name| name.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default()
    });

    let mut infos = HashMap::<String, ActiveModOrderInfo>::new();
    for path in mod_dirs {
        let Ok(mod_dir) = fs::canonicalize(&path) else {
            continue;
        };
        if !mod_dir.starts_with(&root) {
            continue;
        }
        let mut version_dirs = Vec::new();
        if let Ok(entries) = fs::read_dir(&mod_dir) {
            for entry in entries.flatten() {
                if !entry.file_type().is_ok_and(|file_type| file_type.is_dir()) {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                if is_mlos_version_folder(&name) {
                    version_dirs.push((name, entry.path()));
                }
            }
        }
        version_dirs.sort_by(|left, right| {
            compare_version_paths(&left.0, &right.0).then_with(|| left.0.cmp(&right.0))
        });

        let latest_version = version_dirs.iter().rev().find_map(|(_, version_dir)| {
            read_mod_info_for_order(&mod_dir, &version_dir.join("mod.info"))
                .map(|fields| (version_dir.clone(), fields))
        });
        let common_fields = read_mod_info_for_order(&mod_dir, &mod_dir.join("common/mod.info"));
        let root_fields = read_mod_info_for_order(&mod_dir, &mod_dir.join("mod.info"));
        let Some(primary_fields) = latest_version
            .as_ref()
            .map(|(_, fields)| fields)
            .or(common_fields.as_ref())
            .or(root_fields.as_ref())
        else {
            continue;
        };

        let Some(mod_id) = primary_fields
            .id
            .as_deref()
            .or_else(|| root_fields.as_ref().and_then(|fields| fields.id.as_deref()))
        else {
            continue;
        };
        let Some(index) = mod_id_reference_index(active_mod_ids, mod_id) else {
            continue;
        };
        let id = active_mod_ids[index].clone();
        let category = latest_version
            .as_ref()
            .and_then(|(_, fields)| fields.category.as_deref())
            .or_else(|| {
                common_fields
                    .as_ref()
                    .and_then(|fields| fields.category.as_deref())
            })
            .or_else(|| {
                root_fields
                    .as_ref()
                    .and_then(|fields| fields.category.as_deref())
            })
            .and_then(canonical_mlos_category)
            .unwrap_or_else(|| "undefined".into());
        let mut content_dirs = vec![
            latest_version
                .as_ref()
                .map(|(version_dir, _)| version_dir.clone())
                .unwrap_or_else(|| mod_dir.clone()),
        ];
        let common_dir = mod_dir.join("common");
        if common_dir.is_dir() {
            content_dirs.push(common_dir);
        }

        let mut info = ActiveModOrderInfo {
            id: id.clone(),
            name: primary_fields
                .name
                .clone()
                .or_else(|| root_fields.as_ref().and_then(|fields| fields.name.clone()))
                .unwrap_or_default(),
            category,
            content_dirs,
            has_metadata: true,
            ..ActiveModOrderInfo::default()
        };
        for fields in [
            latest_version.as_ref().map(|(_, fields)| fields),
            common_fields.as_ref(),
            root_fields.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            extend_unique_mod_ids(&mut info.rules.require, &fields.require);
            extend_unique_mod_ids(&mut info.rules.after, &fields.load_mod_after);
            extend_unique_mod_ids(&mut info.rules.before, &fields.load_mod_before);
        }
        info.rules.load_first = root_fields
            .as_ref()
            .and_then(|fields| fields.load_first.as_deref())
            .or_else(|| {
                latest_version
                    .as_ref()
                    .and_then(|(_, fields)| fields.load_first.as_deref())
            })
            .or_else(|| {
                common_fields
                    .as_ref()
                    .and_then(|fields| fields.load_first.as_deref())
            })
            .map(parse_mod_load_placement);
        info.rules.load_last = root_fields
            .as_ref()
            .and_then(|fields| fields.load_last.as_deref())
            .or_else(|| {
                latest_version
                    .as_ref()
                    .and_then(|(_, fields)| fields.load_last.as_deref())
            })
            .or_else(|| {
                common_fields
                    .as_ref()
                    .and_then(|fields| fields.load_last.as_deref())
            })
            .map(parse_mod_load_placement);

        infos.entry(normalize_mod_order_id(&id)).or_insert(info);
    }
    infos
}

fn read_mod_info_for_order(mod_dir: &Path, candidate: &Path) -> Option<ModInfoFields> {
    let canonical_file = fs::canonicalize(candidate).ok()?;
    if !canonical_file.starts_with(mod_dir) || !canonical_file.is_file() {
        return None;
    }
    let relative = canonical_file.strip_prefix(mod_dir).ok()?;
    let components = relative
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(value) => value.to_str(),
            _ => None,
        })
        .collect::<Vec<_>>();
    mod_info_location(&components)?;
    let contents = fs::read_to_string(canonical_file).ok()?;
    Some(parse_mod_info_fields(&contents))
}

fn mod_id_reference_index(mod_ids: &[String], reference: &str) -> Option<usize> {
    let reference = normalize_mod_order_id(reference);
    if let Some(index) = mod_ids
        .iter()
        .position(|mod_id| normalize_mod_order_id(mod_id) == reference)
    {
        return Some(index);
    }
    let reference_tail = reference.rsplit('/').next().unwrap_or(&reference);
    let matches = mod_ids
        .iter()
        .enumerate()
        .filter(|(_, mod_id)| {
            normalize_mod_order_id(mod_id)
                .rsplit('/')
                .next()
                .unwrap_or_default()
                == reference_tail
        })
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    match matches.as_slice() {
        [index] => Some(*index),
        _ => None,
    }
}

fn normalize_mod_order_id(value: &str) -> String {
    value
        .trim()
        .trim_start_matches(|character| character == '/' || character == '\\')
        .replace('\\', "/")
        .to_ascii_lowercase()
}

fn read_mod_sorting_rules(lua_dir: &Path) -> HashMap<String, ModLoadOrderRules> {
    let Ok(contents) = fs::read_to_string(lua_dir.join("sorting_rules.txt")) else {
        return HashMap::new();
    };
    let mut rules = HashMap::<String, ModLoadOrderRules>::new();
    let mut current_mod: Option<String> = None;

    for raw_line in contents.lines() {
        let line = raw_line.trim().trim_start_matches('\u{feff}');
        if line.is_empty()
            || line.starts_with('#')
            || line.starts_with(';')
            || line.starts_with("--")
        {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let reference = line[1..line.len() - 1].trim();
            current_mod = (!reference.is_empty()).then(|| normalize_mod_order_id(reference));
            if let Some(reference) = &current_mod {
                rules.entry(reference.clone()).or_default();
            }
            continue;
        }
        let (Some(reference), Some((key, value))) = (current_mod.as_ref(), line.split_once('='))
        else {
            continue;
        };
        let rule = rules.entry(reference.clone()).or_default();
        match key.trim().to_ascii_lowercase().as_str() {
            "loadafter" | "loadmodafter" => {
                extend_unique_mod_ids(&mut rule.after, &parse_mod_id_list(value));
            }
            "loadbefore" | "loadmodbefore" => {
                extend_unique_mod_ids(&mut rule.before, &parse_mod_id_list(value));
            }
            "loadfirst" => rule.load_first = Some(parse_mod_load_placement(value)),
            "loadlast" => rule.load_last = Some(parse_mod_load_placement(value)),
            "category" => rule.category = canonical_mlos_category(value.trim()),
            _ => {}
        }
    }
    rules
}

fn read_game_language(lua_dir: &Path) -> String {
    let Some(profile_dir) = lua_dir.parent() else {
        return String::new();
    };
    let Ok(contents) = fs::read_to_string(profile_dir.join("options.ini")) else {
        return String::new();
    };
    contents
        .lines()
        .filter_map(|line| line.split_once('='))
        .find(|(key, value)| {
            key.trim().eq_ignore_ascii_case("language") && !value.trim().is_empty()
        })
        .map(|(_, value)| value.trim().trim_matches(['"', '\'']).to_ascii_uppercase())
        .unwrap_or_default()
}

fn infer_mlos_category(info: &ActiveModOrderInfo, game_language: &str) -> String {
    let has = |relative: &str| {
        info.content_dirs
            .iter()
            .any(|root| root.join(relative).is_dir())
    };
    let has_models = has("media/models_X") || has("media/models");
    let has_textures = has("media/textures") || has("media/texturepacks");
    let has_vehicle_models = has("media/models_X/vehicles") || has("media/models/vehicles");
    let has_code = [
        "media/lua/client",
        "media/lua/server",
        "media/scripts",
        "media/shared",
    ]
    .iter()
    .any(|relative| has(relative));
    let has_ui = has("media/textures/ui") && has("media/ui");
    let has_translation = info.content_dirs.iter().any(|root| {
        let Ok(entries) = fs::read_dir(root.join("media/lua/shared/Translate")) else {
            return false;
        };
        entries.flatten().any(|entry| {
            entry.file_type().is_ok_and(|file_type| file_type.is_dir())
                && entry
                    .file_name()
                    .to_string_lossy()
                    .eq_ignore_ascii_case(game_language)
        })
    });
    let has_resource = has("media/resource");
    let has_map = info.content_dirs.iter().any(|root| {
        let Ok(entries) = fs::read_dir(root.join("media/maps")) else {
            return false;
        };
        entries
            .flatten()
            .any(|entry| entry.file_type().is_ok_and(|file_type| file_type.is_dir()))
    });
    let name = info.name.to_ascii_lowercase();
    let is_tweak = [
        "framework",
        " api",
        "_api",
        "tweak",
        "interface",
        "utilit",
        "bugfix",
    ]
    .iter()
    .any(|part| name.contains(part));

    let mut category = "undefined".to_string();
    apply_inferred_mlos_category(
        &mut category,
        "translation",
        has_translation && !(has_code || has_models || has_textures),
    );
    apply_inferred_mlos_category(&mut category, "ui", has_ui);
    apply_inferred_mlos_category(
        &mut category,
        "clothes",
        has("media/models_X/Skinned") && has_textures,
    );
    apply_inferred_mlos_category(
        &mut category,
        "code",
        has_code && !(has_models || has_textures || has_ui || has_resource),
    );
    apply_inferred_mlos_category(&mut category, "tweaks", is_tweak);
    apply_inferred_mlos_category(&mut category, "vehicle", has_vehicle_models && has_textures);
    apply_inferred_mlos_category(&mut category, "map", has_map);
    apply_inferred_mlos_category(
        &mut category,
        "resource",
        (has_textures || has_resource) && !(has_code || has_models || has_map || has_ui),
    );
    let is_undefined = category == "undefined";
    apply_inferred_mlos_category(&mut category, "other", is_undefined);
    category
}

fn apply_inferred_mlos_category(category: &mut String, candidate: &str, enabled: bool) {
    if enabled && mlos_category_rank(category) > mlos_category_rank(candidate) {
        *category = candidate.to_string();
    }
}

fn canonical_mlos_category(value: &str) -> Option<String> {
    MLOS_CATEGORY_ORDER
        .iter()
        .find(|category| category.eq_ignore_ascii_case(value.trim()))
        .map(|category| (*category).to_string())
}

fn mlos_category_rank(category: &str) -> usize {
    MLOS_CATEGORY_ORDER
        .iter()
        .position(|candidate| candidate.eq_ignore_ascii_case(category))
        .unwrap_or(MLOS_CATEGORY_ORDER.len() - 1)
}

fn parse_mod_load_placement(value: &str) -> ModLoadPlacement {
    match value.trim().to_ascii_lowercase().as_str() {
        "on" | "true" => ModLoadPlacement::On,
        "category" => ModLoadPlacement::Category,
        _ => ModLoadPlacement::Off,
    }
}

fn load_placement_rank(placement: ModLoadPlacement) -> u8 {
    match placement {
        ModLoadPlacement::On => 0,
        ModLoadPlacement::Category => 1,
        ModLoadPlacement::Off => 2,
    }
}

fn extend_unique_mod_ids(target: &mut Vec<String>, values: &[String]) {
    for value in values {
        if !target
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(value))
        {
            target.push(value.clone());
        }
    }
}

fn active_mod_id(line: &str) -> Option<&str> {
    let (key, value) = line.trim().trim_end_matches(',').split_once('=')?;
    (key.trim() == "mod").then_some(value.trim())
}

fn add_active_mod(
    active_ids: &mut Vec<String>,
    seen: &mut HashSet<String>,
    id: &str,
) -> Result<(), String> {
    if id.trim().is_empty()
        || id
            .chars()
            .any(|character| character.is_control() || matches!(character, '{' | '}' | ',' | '='))
    {
        return Err("Um ID de mod é inválido para a lista ativa do jogo.".into());
    }
    let id = id.trim();
    if seen.insert(id.to_string()) {
        active_ids.push(id.to_string());
    }
    Ok(())
}

fn package_manifest_path(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(settings_path(app)?.with_file_name("mods-manifest.json"))
}

fn read_package_manifest(app: &AppHandle) -> Option<PackageManifest> {
    let path = package_manifest_path(app).ok()?;
    let bytes = fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn package_mods_are_installed(
    mods_dir: &Path,
    package_mods: &[ModInstallSummary],
) -> Result<bool, String> {
    if package_mods.is_empty() {
        return Ok(true);
    }

    let root_metadata = match fs::symlink_metadata(mods_dir) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err("Não foi possível acessar a pasta de mods.".to_string()),
    };
    if root_metadata.file_type().is_symlink() || !root_metadata.is_dir() {
        return Err("A pasta de mods não é um diretório válido.".into());
    }

    let root = fs::canonicalize(mods_dir)
        .map_err(|_| "Não foi possível acessar a pasta de mods.".to_string())?;
    for package_mod in package_mods {
        if !is_safe_mod_folder_name(&package_mod.folder_name) {
            return Ok(false);
        }

        let mod_dir = root.join(&package_mod.folder_name);
        let metadata = match fs::symlink_metadata(&mod_dir) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(_) => return Err("Não foi possível acessar uma pasta de mod.".to_string()),
        };
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Ok(false);
        }
        if read_installed_mod_info(&root, &mod_dir)?.is_none() {
            return Ok(false);
        }
    }

    Ok(true)
}

fn write_package_manifest(
    app: &AppHandle,
    mods: &[ModInstallSummary],
    source_revision: Option<String>,
    archive_hashes: BTreeMap<String, String>,
) -> Result<(), String> {
    let path = package_manifest_path(app)?;
    let manifest = PackageManifest {
        mods: mods.to_vec(),
        source_revision,
        archive_hashes,
    };
    let bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|_| "Não foi possível registrar o pacote de mods.".to_string())?;
    let temporary = path.with_file_name(format!(".mods-manifest-{}.tmp", std::process::id()));
    let backup = path.with_file_name("mods-manifest.backup");
    fs::write(&temporary, bytes)
        .map_err(|_| "Não foi possível registrar o pacote de mods.".to_string())?;
    if path.exists() {
        let _ = fs::remove_file(&backup);
        if fs::rename(&path, &backup).is_err() {
            let _ = fs::remove_file(&temporary);
            return Err("Não foi possível atualizar o registro dos mods instalados.".into());
        }
    }
    if fs::rename(&temporary, &path).is_err() {
        if backup.exists() {
            let _ = fs::rename(&backup, &path);
        }
        let _ = fs::remove_file(&temporary);
        return Err("Não foi possível atualizar o registro dos mods instalados.".into());
    }
    let _ = fs::remove_file(backup);
    Ok(())
}

fn archive_hashes_match(installed: &BTreeMap<String, String>, remote: &[RemoteModArchive]) -> bool {
    installed.len() == remote.len()
        && remote.iter().all(|mod_info| {
            installed
                .get(&mod_info.folder_name.to_ascii_lowercase())
                .is_some_and(|hash| hash.eq_ignore_ascii_case(&mod_info.sha256))
        })
}

fn installed_mods_snapshot(app: &AppHandle) -> Result<InstalledModsSnapshot, String> {
    let manifest = read_package_manifest(app);
    let package_folders = manifest
        .as_ref()
        .map(|manifest| {
            manifest
                .mods
                .iter()
                .map(|mod_info| mod_info.folder_name.to_ascii_lowercase())
                .collect::<HashSet<_>>()
        })
        .unwrap_or_default();
    let mods = scan_installed_mods(&user_mods_dir(app)?)?
        .into_iter()
        .map(|(summary, has_thumbnail)| InstalledMod {
            in_last_package: package_folders.contains(&summary.folder_name.to_ascii_lowercase()),
            folder_name: summary.folder_name,
            id: summary.id,
            name: summary.name,
            version: summary.version,
            supported_builds: summary.supported_builds,
            has_thumbnail,
        })
        .collect();
    let (presets, preset_error) = match read_saved_mod_presets(app) {
        Ok(presets) => (presets, None),
        Err(error) => (Vec::new(), Some(error)),
    };

    Ok(InstalledModsSnapshot {
        mods,
        package_known: manifest.is_some(),
        presets,
        preset_error,
    })
}

fn saved_mod_presets_path(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(user_lua_dir(app)?.join("pz_modlist_settings.cfg"))
}

fn user_lua_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let home = app
        .path()
        .home_dir()
        .map_err(|_| "Não foi possível encontrar o perfil do usuário.".to_string())?;
    Ok(home.join("Zomboid").join("Lua"))
}

fn read_saved_mod_presets(app: &AppHandle) -> Result<Vec<SavedModPreset>, String> {
    let path = saved_mod_presets_path(app)?;
    if !path.exists() {
        return Ok(Vec::new());
    }

    let bytes =
        fs::read(path).map_err(|_| "Não foi possível ler os presets do jogo.".to_string())?;
    let contents = String::from_utf8_lossy(&bytes);
    Ok(contents
        .lines()
        .filter_map(|line| {
            let (name, raw_mods) = line.trim().split_once(':')?;
            let name = name.trim();
            if name.is_empty() || name.eq_ignore_ascii_case("!fav!") {
                return None;
            }
            let mod_ids = raw_mods
                .split(';')
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_string)
                .collect();
            Some(SavedModPreset {
                name: name.to_string(),
                mod_ids,
            })
        })
        .collect())
}

fn activate_saved_mod_preset(app: &AppHandle, preset_name: &str) -> Result<usize, String> {
    let preset = read_saved_mod_presets(app)?
        .into_iter()
        .find(|preset| preset.name == preset_name)
        .ok_or_else(|| {
            "O preset escolhido não foi encontrado. Atualize a lista e tente novamente.".to_string()
        })?;

    if !running_game_processes(&selected_install_dir(app)?)?.is_empty() {
        return Err("Feche o Project Zomboid antes de alterar a lista ativa de mods.".into());
    }

    let mods_dir = user_mods_dir(app)?;
    ensure_directory(&mods_dir, "Não foi possível acessar a pasta de mods.")?;
    let mod_ids = if read_settings(app)?.auto_sort_mod_load_order.unwrap_or(true) {
        order_active_mod_ids(&mods_dir, &user_lua_dir(app)?, &preset.mod_ids)
    } else {
        preset.mod_ids
    };
    update_active_mod_ids(&mods_dir, &mod_ids, false)
}

fn scan_installed_mods(mods_dir: &Path) -> Result<Vec<(ModInstallSummary, bool)>, String> {
    if !mods_dir.exists() {
        return Ok(Vec::new());
    }
    let metadata = fs::symlink_metadata(mods_dir)
        .map_err(|_| "Não foi possível acessar a pasta de mods.".to_string())?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err("A pasta de mods não é um diretório válido.".into());
    }

    let root = fs::canonicalize(mods_dir)
        .map_err(|_| "Não foi possível acessar a pasta de mods.".to_string())?;
    let entries = fs::read_dir(&root)
        .map_err(|_| "Não foi possível listar os mods instalados.".to_string())?;
    let mut mods = Vec::new();

    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|file_type| file_type.is_dir()) {
            continue;
        }
        let folder_name = entry.file_name().to_string_lossy().into_owned();
        if !is_safe_mod_folder_name(&folder_name) {
            continue;
        }
        if let Ok(Some((summary, thumbnail, _))) = read_installed_mod_info(&root, &entry.path()) {
            mods.push((summary, thumbnail.is_some()));
        }
    }

    mods.sort_by(|left, right| {
        left.0
            .name
            .to_lowercase()
            .cmp(&right.0.name.to_lowercase())
            .then_with(|| left.0.folder_name.cmp(&right.0.folder_name))
    });
    Ok(mods)
}

fn read_installed_mod_info(
    mods_root: &Path,
    mod_dir: &Path,
) -> Result<Option<(ModInstallSummary, Option<PathBuf>, Vec<String>)>, String> {
    let mod_dir = fs::canonicalize(mod_dir)
        .map_err(|_| "Não foi possível acessar uma pasta de mod.".to_string())?;
    if !mod_dir.starts_with(mods_root) || !mod_dir.is_dir() {
        return Ok(None);
    }
    let folder_name = mod_dir
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| is_safe_mod_folder_name(name))
        .ok_or_else(|| "O nome da pasta de um mod é inválido.".to_string())?
        .to_string();

    let mut candidates = vec![
        mod_dir.join("common").join("mod.info"),
        mod_dir.join("mod.info"),
    ];
    if let Ok(entries) = fs::read_dir(&mod_dir) {
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|file_type| file_type.is_dir()) {
                continue;
            }
            let version = entry.file_name().to_string_lossy().into_owned();
            if !is_version_folder(&version) {
                continue;
            }
            candidates.push(entry.path().join("common").join("mod.info"));
            candidates.push(entry.path().join("mod.info"));
        }
    }

    let mut chosen: Option<(ModInfoLocation, ModInfoFields)> = None;
    let mut supported_builds = BTreeSet::new();
    let mut available_mod_ids = BTreeSet::new();
    for candidate in candidates {
        if !candidate.is_file() {
            continue;
        }
        let relative = candidate
            .strip_prefix(&mod_dir)
            .map_err(|_| "Um arquivo mod.info saiu da pasta do mod.".to_string())?;
        let components = relative
            .components()
            .filter_map(|component| match component {
                std::path::Component::Normal(value) => value.to_str(),
                _ => None,
            })
            .collect::<Vec<_>>();
        let Some(location) = mod_info_location(&components) else {
            continue;
        };
        let Ok(canonical_file) = fs::canonicalize(&candidate) else {
            continue;
        };
        if !canonical_file.starts_with(&mod_dir) || !canonical_file.is_file() {
            continue;
        }
        let Ok(contents) = fs::read_to_string(canonical_file) else {
            continue;
        };
        if let Some(build) = location.build_name() {
            supported_builds.insert(build);
        }
        let fields = parse_mod_info_fields(&contents);
        if let Some(id) = &fields.id {
            available_mod_ids.insert(id.clone());
        }
        if chosen
            .as_ref()
            .is_none_or(|(current, _)| prefers_mod_info(&location, current))
        {
            chosen = Some((location, fields));
        }
    }

    let Some((_, fields)) = chosen else {
        return Ok(None);
    };
    let thumbnail = find_mod_thumbnail(&mod_dir, &fields);
    let id = fields.id.unwrap_or_else(|| folder_name.clone());
    available_mod_ids.insert(id.clone());
    let summary = ModInstallSummary {
        folder_name,
        id: id.clone(),
        name: fields.name.unwrap_or_else(|| id.clone()),
        version: fields.version,
        supported_builds: supported_builds.into_iter().collect(),
        available_mod_ids: available_mod_ids.into_iter().collect(),
        active_mod_ids: vec![id],
    };
    Ok(Some((summary, thumbnail, fields.require)))
}

fn find_mod_thumbnail(root: &Path, fields: &ModInfoFields) -> Option<PathBuf> {
    let canonical_root = fs::canonicalize(root).ok()?;
    let mut candidates = Vec::new();
    for value in [&fields.poster, &fields.icon].into_iter().flatten() {
        let relative = Path::new(value);
        if !relative.is_absolute()
            && relative
                .components()
                .all(|component| matches!(component, std::path::Component::Normal(_)))
        {
            candidates.push(canonical_root.join(relative));
        }
    }
    candidates.extend(
        [
            "poster.png",
            "poster.jpg",
            "poster.jpeg",
            "poster.webp",
            "icon.png",
            "icon.jpg",
            "icon.jpeg",
            "icon.webp",
            "generic.png",
        ]
        .into_iter()
        .map(|name| canonical_root.join(name)),
    );

    candidates.into_iter().find_map(|candidate| {
        let canonical_candidate = fs::canonicalize(candidate).ok()?;
        (canonical_candidate.starts_with(&canonical_root) && canonical_candidate.is_file())
            .then_some(canonical_candidate)
    })
}

fn installed_mod_thumbnail(app: &AppHandle, folder_name: &str) -> Result<Option<String>, String> {
    if !is_safe_mod_folder_name(folder_name) {
        return Err("O nome da pasta do mod é inválido.".into());
    }
    let mods_dir = user_mods_dir(app)?;
    let metadata = fs::symlink_metadata(&mods_dir)
        .map_err(|_| "A pasta local de mods não foi encontrada.".to_string())?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err("A pasta local de mods não é válida.".into());
    }
    let mods_root = fs::canonicalize(&mods_dir)
        .map_err(|_| "Não foi possível acessar a pasta local de mods.".to_string())?;
    let mod_dir = mods_root.join(folder_name);
    let metadata =
        fs::symlink_metadata(&mod_dir).map_err(|_| "O mod não está mais instalado.".to_string())?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err("A pasta do mod não é válida.".into());
    }
    let Some((_, Some(thumbnail), _)) = read_installed_mod_info(&mods_root, &mod_dir)? else {
        return Ok(None);
    };
    thumbnail_data(&thumbnail)
}

fn workshop_mod_sources(app: &AppHandle) -> Result<Vec<WorkshopModSource>, String> {
    let mut sources = Vec::new();
    let mut seen = HashSet::new();

    for library in workshop_library_roots(app)? {
        let content_dir = library
            .join("steamapps")
            .join("workshop")
            .join("content")
            .join("108600");
        let Ok(content_root) = fs::canonicalize(&content_dir) else {
            continue;
        };
        let Ok(items) = fs::read_dir(&content_root) else {
            continue;
        };

        for item_entry in items.flatten() {
            let workshop_item_id = item_entry.file_name().to_string_lossy().into_owned();
            if !is_safe_workshop_item_id(&workshop_item_id) {
                continue;
            }
            let item_path = item_entry.path();
            let Ok(metadata) = fs::symlink_metadata(&item_path) else {
                continue;
            };
            if is_reparse_point(&metadata) || !metadata.is_dir() {
                continue;
            }
            let Ok(item_root) = fs::canonicalize(&item_path) else {
                continue;
            };
            if !item_root.starts_with(&content_root) {
                continue;
            }

            for mods_path in [
                item_root.join("mods"),
                item_root.join("Contents").join("mods"),
            ] {
                let Ok(mods_root) = fs::canonicalize(&mods_path) else {
                    continue;
                };
                if !mods_root.starts_with(&item_root) || !mods_root.is_dir() {
                    continue;
                }
                let Ok(mod_entries) = fs::read_dir(&mods_root) else {
                    continue;
                };

                for mod_entry in mod_entries.flatten() {
                    let folder_name = mod_entry.file_name().to_string_lossy().into_owned();
                    if !is_safe_mod_folder_name(&folder_name) {
                        continue;
                    }
                    let mod_path = mod_entry.path();
                    let Ok(metadata) = fs::symlink_metadata(&mod_path) else {
                        continue;
                    };
                    if is_reparse_point(&metadata) || !metadata.is_dir() {
                        continue;
                    }
                    let Ok(Some((summary, thumbnail, required_mod_ids))) =
                        read_installed_mod_info(&mods_root, &mod_path)
                    else {
                        continue;
                    };
                    let Ok(canonical_mod_path) = fs::canonicalize(&mod_path) else {
                        continue;
                    };
                    if !canonical_mod_path.starts_with(&mods_root) {
                        continue;
                    }
                    let key = format!(
                        "{}:{}",
                        workshop_item_id.to_ascii_lowercase(),
                        summary.folder_name.to_ascii_lowercase()
                    );
                    if !seen.insert(key) {
                        continue;
                    }
                    sources.push(WorkshopModSource {
                        item: WorkshopMod {
                            workshop_item_id: workshop_item_id.clone(),
                            folder_name: summary.folder_name,
                            id: summary.id,
                            available_mod_ids: summary.available_mod_ids,
                            name: summary.name,
                            version: summary.version,
                            supported_builds: summary.supported_builds,
                            required_mod_ids: required_mod_ids.clone(),
                            has_thumbnail: thumbnail.is_some(),
                        },
                        path: canonical_mod_path,
                        dependency: false,
                    });
                }
            }
        }
    }

    sources.sort_by(|left, right| {
        left.item
            .name
            .to_lowercase()
            .cmp(&right.item.name.to_lowercase())
            .then_with(|| left.item.workshop_item_id.cmp(&right.item.workshop_item_id))
            .then_with(|| left.item.folder_name.cmp(&right.item.folder_name))
    });
    Ok(sources)
}

fn is_safe_workshop_item_id(value: &str) -> bool {
    value.parse::<u64>().is_ok_and(|id| id > 0)
}

fn workshop_mod_source_for_selection(
    app: &AppHandle,
    selection: &WorkshopModSelection,
) -> Result<WorkshopModSource, String> {
    if !is_safe_workshop_item_id(&selection.workshop_item_id)
        || !is_safe_mod_folder_name(&selection.folder_name)
    {
        return Err("A seleção contém um mod do Workshop inválido.".into());
    }

    for library in workshop_library_roots(app)? {
        let content_root = library
            .join("steamapps")
            .join("workshop")
            .join("content")
            .join("108600");
        let item_path = content_root.join(&selection.workshop_item_id);
        let Ok(item_metadata) = fs::symlink_metadata(&item_path) else {
            continue;
        };
        if is_reparse_point(&item_metadata) || !item_metadata.is_dir() {
            continue;
        }
        let item_root = fs::canonicalize(&item_path)
            .map_err(|_| "Não foi possível acessar o mod do Workshop.".to_string())?;
        let content_root = fs::canonicalize(content_root)
            .map_err(|_| "Não foi possível acessar a pasta do Workshop.".to_string())?;
        if !item_root.starts_with(&content_root) {
            continue;
        }

        for mods_path in [
            item_root.join("mods"),
            item_root.join("Contents").join("mods"),
        ] {
            let Ok(mods_root) = fs::canonicalize(&mods_path) else {
                continue;
            };
            if !mods_root.starts_with(&item_root) || !mods_root.is_dir() {
                continue;
            }
            let mod_path = mods_root.join(&selection.folder_name);
            let Ok(mod_metadata) = fs::symlink_metadata(&mod_path) else {
                continue;
            };
            if is_reparse_point(&mod_metadata) || !mod_metadata.is_dir() {
                continue;
            }
            let Some((summary, thumbnail, required_mod_ids)) =
                read_installed_mod_info(&mods_root, &mod_path)?
            else {
                continue;
            };
            if !summary
                .folder_name
                .eq_ignore_ascii_case(&selection.folder_name)
            {
                continue;
            }
            return Ok(WorkshopModSource {
                item: WorkshopMod {
                    workshop_item_id: selection.workshop_item_id.clone(),
                    folder_name: summary.folder_name,
                    id: summary.id,
                    available_mod_ids: summary.available_mod_ids,
                    name: summary.name,
                    version: summary.version,
                    supported_builds: summary.supported_builds,
                    required_mod_ids: required_mod_ids.clone(),
                    has_thumbnail: thumbnail.is_some(),
                },
                path: fs::canonicalize(&mod_path)
                    .map_err(|_| "Não foi possível acessar o mod do Workshop.".to_string())?,
                dependency: false,
            });
        }
    }

    Err("O mod selecionado não está mais disponível no Workshop. Atualize a lista.".into())
}

fn workshop_thumbnail_data(mod_path: &Path) -> Result<Option<String>, String> {
    let mods_root = mod_path
        .parent()
        .ok_or_else(|| "Não foi possível acessar o mod do Workshop.".to_string())?;
    let Some((_, Some(thumbnail), _)) = read_installed_mod_info(mods_root, mod_path)? else {
        return Ok(None);
    };
    thumbnail_data(&thumbnail)
}

fn thumbnail_data(thumbnail: &Path) -> Result<Option<String>, String> {
    let metadata = fs::metadata(thumbnail)
        .map_err(|_| "Não foi possível ler a miniatura do mod.".to_string())?;
    if !metadata.is_file() || metadata.len() > 3 * 1024 * 1024 {
        return Ok(None);
    }
    let bytes =
        fs::read(thumbnail).map_err(|_| "Não foi possível ler a miniatura do mod.".to_string())?;
    let mime = match thumbnail
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        _ => "image/png",
    };
    Ok(Some(format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    )))
}

fn resolve_workshop_mod_import(
    app: &AppHandle,
    selections: Vec<WorkshopModSelection>,
) -> Result<ResolvedWorkshopModImport, String> {
    if selections.is_empty() {
        return Err("Selecione pelo menos um mod do Workshop.".into());
    }
    let catalog = workshop_mod_sources(app)?;
    let mut by_selection = HashMap::new();
    let mut by_mod_id: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, source) in catalog.iter().enumerate() {
        by_selection.insert(
            format!(
                "{}:{}",
                source.item.workshop_item_id.to_ascii_lowercase(),
                source.item.folder_name.to_ascii_lowercase()
            ),
            index,
        );
        for mod_id in &source.item.available_mod_ids {
            let candidates = by_mod_id.entry(mod_id.to_ascii_lowercase()).or_default();
            if !candidates.contains(&index) {
                candidates.push(index);
            }
        }
    }

    let mods_dir = user_mods_dir(app)?;
    let local_mods = scan_installed_mods(&mods_dir)?;
    let local_mod_ids = local_mods
        .iter()
        .flat_map(|(summary, _)| summary.available_mod_ids.iter().cloned())
        .chain(local_mods.iter().map(|(summary, _)| summary.id.clone()))
        .map(|id| id.to_ascii_lowercase())
        .collect::<HashSet<_>>();

    let mut sources = Vec::new();
    let mut included = HashMap::new();
    let mut requirement_queue = Vec::new();
    for selection in selections {
        if !is_safe_workshop_item_id(&selection.workshop_item_id)
            || !is_safe_mod_folder_name(&selection.folder_name)
        {
            return Err("A seleção contém um mod do Workshop inválido.".into());
        }
        let key = format!(
            "{}:{}",
            selection.workshop_item_id.to_ascii_lowercase(),
            selection.folder_name.to_ascii_lowercase()
        );
        let Some(index) = by_selection.get(&key).copied() else {
            return Err("Um mod selecionado não está mais disponível. Atualize a lista.".into());
        };
        if included.contains_key(&key) {
            continue;
        }
        let mut source = catalog[index].clone();
        source.dependency = false;
        for required in &source.item.required_mod_ids {
            requirement_queue.push((required.clone(), source.item.workshop_item_id.clone()));
        }
        included.insert(key, sources.len());
        sources.push(source);
    }

    let mut visited_dependencies = HashSet::new();
    let mut unresolved_dependencies = Vec::new();
    let mut cursor = 0;
    while cursor < requirement_queue.len() {
        let (required_id, parent_item_id) = requirement_queue[cursor].clone();
        cursor += 1;
        let id_key = required_id.to_ascii_lowercase();
        if local_mod_ids.contains(&id_key) || !visited_dependencies.insert(id_key.clone()) {
            continue;
        }
        let Some(candidates) = by_mod_id.get(&id_key) else {
            unresolved_dependencies.push(required_id);
            continue;
        };
        let same_item = candidates
            .iter()
            .copied()
            .filter(|index| catalog[*index].item.workshop_item_id == parent_item_id)
            .collect::<Vec<_>>();
        let candidate = if same_item.len() == 1 {
            Some(same_item[0])
        } else if candidates.len() == 1 {
            Some(candidates[0])
        } else {
            None
        };
        let Some(index) = candidate else {
            unresolved_dependencies.push(required_id);
            continue;
        };
        let source = catalog[index].clone();
        let key = format!(
            "{}:{}",
            source.item.workshop_item_id.to_ascii_lowercase(),
            source.item.folder_name.to_ascii_lowercase()
        );
        if !included.contains_key(&key) {
            for required in &source.item.required_mod_ids {
                requirement_queue.push((required.clone(), source.item.workshop_item_id.clone()));
            }
            let mut source = source;
            source.dependency = true;
            included.insert(key, sources.len());
            sources.push(source);
        }
    }

    unresolved_dependencies.sort_by_key(|id| id.to_ascii_lowercase());
    unresolved_dependencies.dedup_by(|left, right| left.eq_ignore_ascii_case(right));
    let mut folder_owners = HashMap::new();
    for source in &sources {
        if let Some(owner) = folder_owners.insert(
            source.item.folder_name.to_ascii_lowercase(),
            source.item.workshop_item_id.clone(),
        ) && owner != source.item.workshop_item_id
        {
            return Err(
                "A seleção contém mods diferentes com o mesmo nome de pasta. Selecione apenas um deles."
                    .into(),
            );
        }
    }
    let mut replacement_folders = Vec::new();
    if mods_dir.exists() {
        let metadata = fs::symlink_metadata(&mods_dir)
            .map_err(|_| "A pasta local de mods não é válida.".to_string())?;
        if is_reparse_point(&metadata) || !metadata.is_dir() {
            return Err("A pasta local de mods não é válida.".into());
        }
        let mods_root = fs::canonicalize(&mods_dir)
            .map_err(|_| "Não foi possível acessar a pasta local de mods.".to_string())?;
        for source in &sources {
            let destination = mods_root.join(&source.item.folder_name);
            match fs::symlink_metadata(&destination) {
                Ok(metadata) if is_reparse_point(&metadata) || !metadata.is_dir() => {
                    return Err("A pasta local de destino de um mod não é válida.".into());
                }
                Ok(_) => replacement_folders.push(source.item.folder_name.clone()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => {
                    return Err("Não foi possível conferir a pasta local de destino.".into());
                }
            }
        }
    }
    replacement_folders.sort_by_key(|folder| folder.to_ascii_lowercase());
    replacement_folders.dedup_by(|left, right| left.eq_ignore_ascii_case(right));

    Ok(ResolvedWorkshopModImport {
        sources,
        replacement_folders,
        unresolved_dependencies,
    })
}

fn workshop_import_entries(sources: &[WorkshopModSource]) -> Vec<WorkshopModImportEntry> {
    sources
        .iter()
        .map(|source| WorkshopModImportEntry {
            workshop_item_id: source.item.workshop_item_id.clone(),
            folder_name: source.item.folder_name.clone(),
            id: source.item.id.clone(),
            name: source.item.name.clone(),
            is_dependency: source.dependency,
        })
        .collect()
}

fn install_workshop_mods_inner(
    app: AppHandle,
    selections: Vec<WorkshopModSelection>,
    replace_folders: Vec<String>,
    cancelled: Arc<AtomicBool>,
) -> Result<WorkshopModImportResult, String> {
    let mut import = resolve_workshop_mod_import(&app, selections)?;
    let authorized_replacements = normalized_folder_set(replace_folders)?;
    let expected_replacements = normalized_folder_set(import.replacement_folders.clone())?;
    if authorized_replacements != expected_replacements {
        return Err("A lista de mods mudou. Revise a cópia antes de continuar.".into());
    }

    let mods_dir = user_mods_dir(&app)?;
    ensure_directory(&mods_dir, "Não foi possível acessar a pasta de mods.")?;
    let mut total_size = 0u64;
    for source in &import.sources {
        total_size = total_size
            .checked_add(workshop_mod_directory_size(&source.path, &source.path)?)
            .ok_or_else(|| "O tamanho dos mods excede o limite suportado.".to_string())?;
    }
    let free_space = available_space(&mods_dir)
        .map_err(|_| "Não foi possível verificar o espaço livre na pasta de mods.".to_string())?;
    if total_size > 0 && free_space < total_size.saturating_add(MODS_DISK_MARGIN) {
        return Err("Não há espaço livre suficiente para copiar os mods selecionados.".into());
    }

    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let staging = mods_dir.join(format!(
        ".pz-launcher-workshop-staging-{}-{timestamp}",
        std::process::id()
    ));
    let backup = mods_dir.join(format!(
        ".pz-launcher-workshop-recovery-{}-{timestamp}",
        std::process::id()
    ));
    fs::create_dir(&staging)
        .map_err(|_| "Não foi possível preparar a cópia dos mods do Workshop.".to_string())?;

    let copy_result = (|| {
        let mut completed = 0u64;
        let mut last_update = Instant::now();
        emit_progress(&app, "copying", 0, total_size);
        for source in &import.sources {
            if cancelled.load(Ordering::Acquire) {
                return Err("Cópia dos mods cancelada.".to_string());
            }
            copy_workshop_mod_directory(
                &source.path,
                &source.path,
                &staging.join(&source.item.folder_name),
                &cancelled,
                &mut completed,
                total_size,
                &mut |completed, total| {
                    if last_update.elapsed() >= Duration::from_millis(100) || completed == total {
                        emit_progress(&app, "copying", completed, total);
                        last_update = Instant::now();
                    }
                },
            )?;
        }
        if cancelled.load(Ordering::Acquire) {
            return Err("Cópia dos mods cancelada.".into());
        }

        let replacement_folders = normalized_folder_set(import.replacement_folders.clone())?;
        let current = current_workshop_replacements(&mods_dir, &import.sources)?;
        if replacement_folders != current {
            return Err("A pasta local mudou. Revise a cópia antes de continuar.".into());
        }

        emit_progress(&app, "installing", 0, import.sources.len() as u64);
        let summaries = import
            .sources
            .iter()
            .map(|source| ModInstallSummary {
                folder_name: source.item.folder_name.clone(),
                id: source.item.id.clone(),
                name: source.item.name.clone(),
                version: source.item.version.clone(),
                supported_builds: source.item.supported_builds.clone(),
                available_mod_ids: source.item.available_mod_ids.clone(),
                active_mod_ids: source.item.available_mod_ids.clone(),
            })
            .collect::<Vec<_>>();
        install_staged_mods(
            &staging,
            &mods_dir,
            &backup,
            &summaries,
            |completed, total| {
                emit_progress(&app, "installing", completed, total);
            },
        )?;
        Ok(())
    })();

    if staging.exists() {
        let _ = fs::remove_dir_all(&staging);
    }
    copy_result?;
    emit_progress(&app, "complete", total_size, total_size);

    let entries = workshop_import_entries(&import.sources);
    Ok(WorkshopModImportResult {
        entries,
        unresolved_dependencies: std::mem::take(&mut import.unresolved_dependencies),
    })
}

fn normalized_folder_set(folders: Vec<String>) -> Result<HashSet<String>, String> {
    let mut normalized = HashSet::new();
    for folder in folders {
        if !is_safe_mod_folder_name(&folder) {
            return Err("A confirmação contém uma pasta de mod inválida.".into());
        }
        normalized.insert(folder.to_ascii_lowercase());
    }
    Ok(normalized)
}

fn current_workshop_replacements(
    mods_dir: &Path,
    sources: &[WorkshopModSource],
) -> Result<HashSet<String>, String> {
    let mods_root = fs::canonicalize(mods_dir)
        .map_err(|_| "Não foi possível acessar a pasta local de mods.".to_string())?;
    let mut replacements = HashSet::new();
    for source in sources {
        let destination = mods_root.join(&source.item.folder_name);
        match fs::symlink_metadata(&destination) {
            Ok(metadata) if is_reparse_point(&metadata) || !metadata.is_dir() => {
                return Err("A pasta local de destino de um mod não é válida.".into());
            }
            Ok(_) => {
                replacements.insert(source.item.folder_name.to_ascii_lowercase());
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err("Não foi possível conferir a pasta local de destino.".into()),
        }
    }
    Ok(replacements)
}

fn workshop_mod_directory_size(source: &Path, source_root: &Path) -> Result<u64, String> {
    let metadata = fs::symlink_metadata(source)
        .map_err(|_| "Não foi possível ler um arquivo do mod do Workshop.".to_string())?;
    if is_reparse_point(&metadata) {
        return Err(
            "Um mod do Workshop contém um link que não pode ser copiado com segurança.".into(),
        );
    }
    let canonical = fs::canonicalize(source)
        .map_err(|_| "Não foi possível acessar um arquivo do mod do Workshop.".to_string())?;
    if !canonical.starts_with(source_root) {
        return Err("Um arquivo do mod saiu da pasta do Workshop.".into());
    }
    if metadata.is_file() {
        return Ok(metadata.len());
    }
    if !metadata.is_dir() {
        return Err("Um mod do Workshop contém um tipo de arquivo não suportado.".into());
    }

    let mut total = 0u64;
    for entry in fs::read_dir(source)
        .map_err(|_| "Não foi possível ler a pasta do mod do Workshop.".to_string())?
    {
        let entry =
            entry.map_err(|_| "Não foi possível ler um arquivo do mod do Workshop.".to_string())?;
        total = total
            .checked_add(workshop_mod_directory_size(&entry.path(), source_root)?)
            .ok_or_else(|| "O tamanho dos mods excede o limite suportado.".to_string())?;
    }
    Ok(total)
}

fn copy_workshop_mod_directory<F>(
    source: &Path,
    source_root: &Path,
    destination: &Path,
    cancelled: &AtomicBool,
    completed: &mut u64,
    total: u64,
    on_progress: &mut F,
) -> Result<(), String>
where
    F: FnMut(u64, u64),
{
    if cancelled.load(Ordering::Acquire) {
        return Err("Cópia dos mods cancelada.".into());
    }
    let metadata = fs::symlink_metadata(source)
        .map_err(|_| "Não foi possível ler um arquivo do mod do Workshop.".to_string())?;
    if is_reparse_point(&metadata) {
        return Err(
            "Um mod do Workshop contém um link que não pode ser copiado com segurança.".into(),
        );
    }
    let canonical = fs::canonicalize(source)
        .map_err(|_| "Não foi possível acessar um arquivo do mod do Workshop.".to_string())?;
    if !canonical.starts_with(source_root) {
        return Err("Um arquivo do mod saiu da pasta do Workshop.".into());
    }
    if metadata.is_dir() {
        fs::create_dir(destination)
            .map_err(|_| "Não foi possível preparar a pasta local do mod.".to_string())?;
        for entry in fs::read_dir(source)
            .map_err(|_| "Não foi possível ler a pasta do mod do Workshop.".to_string())?
        {
            let entry = entry
                .map_err(|_| "Não foi possível ler um arquivo do mod do Workshop.".to_string())?;
            copy_workshop_mod_directory(
                &entry.path(),
                source_root,
                &destination.join(entry.file_name()),
                cancelled,
                completed,
                total,
                on_progress,
            )?;
        }
        return Ok(());
    }
    if !metadata.is_file() {
        return Err("Um mod do Workshop contém um tipo de arquivo não suportado.".into());
    }

    let mut input = File::open(source)
        .map_err(|_| "Não foi possível abrir um arquivo do mod do Workshop.".to_string())?;
    let mut output = File::create(destination)
        .map_err(|_| "Não foi possível gravar a cópia local do mod.".to_string())?;
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        if cancelled.load(Ordering::Acquire) {
            return Err("Cópia dos mods cancelada.".into());
        }
        let read = input
            .read(&mut buffer)
            .map_err(|_| "Não foi possível ler um arquivo do mod do Workshop.".to_string())?;
        if read == 0 {
            break;
        }
        output
            .write_all(&buffer[..read])
            .map_err(|_| "Não foi possível gravar a cópia local do mod.".to_string())?;
        *completed = completed.saturating_add(read as u64);
        on_progress(*completed, total);
    }
    output
        .flush()
        .map_err(|_| "Não foi possível finalizar a cópia local do mod.".to_string())?;
    Ok(())
}

fn remove_installed_mods_inner<F>(
    app: &AppHandle,
    folder_names: Vec<String>,
    mut on_progress: F,
) -> Result<RemoveModsResult, String>
where
    F: FnMut(u64, u64),
{
    let mods_dir = user_mods_dir(app)?;
    let metadata = fs::symlink_metadata(&mods_dir)
        .map_err(|_| "A pasta local de mods não foi encontrada.".to_string())?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err("A pasta local de mods não é válida.".into());
    }
    let mods_root = fs::canonicalize(&mods_dir)
        .map_err(|_| "Não foi possível acessar a pasta local de mods.".to_string())?;
    let mut selected = Vec::new();
    let mut seen = HashSet::new();
    for folder_name in folder_names {
        if !is_safe_mod_folder_name(&folder_name) {
            return Err("A seleção contém um nome de pasta inválido.".into());
        }
        if seen.insert(folder_name.to_ascii_lowercase()) {
            selected.push(folder_name);
        }
    }

    let total = selected.len() as u64;
    let mut removed = Vec::new();
    let mut failed = Vec::new();
    for (index, folder_name) in selected.into_iter().enumerate() {
        let destination = mods_root.join(&folder_name);
        let result = match fs::symlink_metadata(&destination) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
                Err("A pasta do mod não é válida.".to_string())
            }
            Ok(_) => match fs::canonicalize(&destination) {
                Ok(canonical) if canonical.parent() == Some(mods_root.as_path()) => {
                    fs::remove_dir_all(canonical)
                        .map_err(|_| "Não foi possível remover a pasta do mod.".to_string())
                }
                _ => Err("O caminho do mod saiu da pasta local de mods.".to_string()),
            },
            Err(_) => Err("O mod não está mais instalado.".to_string()),
        };
        match result {
            Ok(()) => removed.push(folder_name.clone()),
            Err(reason) => failed.push(ModRemovalFailure {
                folder_name: folder_name.clone(),
                reason,
            }),
        }
        on_progress((index + 1) as u64, total);
    }
    Ok(RemoveModsResult { removed, failed })
}

fn is_game_install(path: &Path) -> bool {
    path.join("ProjectZomboid64.exe").is_file()
        && path.join("projectzomboid.jar").is_file()
        && path.join("jre64").is_dir()
}

fn validate_steam_install_dir(path: &str) -> Result<String, String> {
    let path = normalize_windows_path(Path::new(path));
    if !path.is_absolute() || !is_game_install(&path) {
        return Err("Escolha a pasta válida da instalação Steam do Project Zomboid.".into());
    }
    Ok(normalized_path_string(&path))
}

fn move_game_installation_inner(
    app: &AppHandle,
    destination_parent: &str,
) -> Result<MoveInstallationResult, String> {
    let source = canonical_game_installation(&selected_install_dir(app)?)?;
    if !running_game_processes(&source)?.is_empty() {
        return Err("Feche o Project Zomboid antes de mover ou excluir a instalação.".into());
    }
    let destination_parent = PathBuf::from(destination_parent);
    if !destination_parent.is_absolute() {
        return Err("Escolha uma pasta de destino válida.".into());
    }
    let destination_parent = fs::canonicalize(destination_parent)
        .map_err(|_| "A pasta de destino não existe ou não pode ser acessada.".to_string())?;
    if !destination_parent.is_dir() {
        return Err("Escolha uma pasta de destino válida.".into());
    }
    if destination_parent.starts_with(&source) {
        return Err("A pasta de destino não pode ficar dentro da instalação atual.".into());
    }

    let folder_name = source
        .file_name()
        .ok_or_else(|| "A pasta da instalação não é válida.".to_string())?;
    let destination = destination_parent.join(folder_name);
    if destination == source {
        return Err("Escolha uma pasta de destino diferente da atual.".into());
    }
    if fs::symlink_metadata(&destination).is_ok() {
        return Err("Já existe uma pasta com esse nome no destino escolhido.".into());
    }

    let mut settings = read_settings(app)?;
    let script_relative_path = settings
        .launch_script
        .as_deref()
        .and_then(|script| relative_path_inside_install(script, &source));
    let mods_relative_path = settings
        .mods_dir
        .as_deref()
        .and_then(|mods_dir| relative_path_inside_install(mods_dir, &source));
    settings.install_dir = Some(normalized_path_string(&destination));
    if let Some(relative_path) = script_relative_path {
        settings.launch_script = Some(normalized_path_string(&destination.join(relative_path)));
    }
    if let Some(relative_path) = mods_relative_path {
        settings.mods_dir = Some(normalized_path_string(&destination.join(relative_path)));
    }

    let was_renamed = match fs::rename(&source, &destination) {
        Ok(()) => true,
        Err(error) if is_cross_device_error(&error) => {
            copy_installation_to_destination(&source, &destination, &destination_parent)?;
            false
        }
        Err(_) => {
            return Err(
                "Não foi possível mover a instalação. Verifique as permissões da pasta de destino."
                    .into(),
            );
        }
    };

    if write_settings(app, &settings).is_err() {
        if was_renamed {
            let _ = fs::rename(&destination, &source);
        } else {
            let _ = fs::remove_dir_all(&destination);
        }
        return Err(
            "Não foi possível salvar o novo local. A instalação original foi mantida.".into(),
        );
    }

    let original_removed = was_renamed || fs::remove_dir_all(&source).is_ok();
    Ok(MoveInstallationResult { original_removed })
}

fn delete_game_installation_inner(app: &AppHandle) -> Result<(), String> {
    let install_dir = selected_install_dir(app)?;
    let install_dir = canonical_game_installation(&install_dir)?;
    if !running_game_processes(&install_dir)?.is_empty() {
        return Err("Feche o Project Zomboid antes de mover ou excluir a instalação.".into());
    }

    let mut settings = read_settings(app)?;
    let previous_settings = settings.clone();
    let reset_launch_script = settings
        .launch_script
        .as_deref()
        .is_some_and(|script| relative_path_inside_install(script, &install_dir).is_some());
    let reset_mods_dir = settings
        .mods_dir
        .as_deref()
        .is_some_and(|mods_dir| relative_path_inside_install(mods_dir, &install_dir).is_some());
    if reset_launch_script {
        settings.launch_script = None;
    }
    if reset_mods_dir {
        settings.mods_dir = None;
    }
    if reset_launch_script || reset_mods_dir {
        write_settings(app, &settings)?;
    }

    if fs::remove_dir_all(&install_dir).is_err() {
        if (reset_launch_script || reset_mods_dir)
            && write_settings(app, &previous_settings).is_err()
        {
            return Err(
                "Não foi possível excluir a instalação nem restaurar as configurações anteriores."
                    .into(),
            );
        }
        return Err(
            "Não foi possível excluir a instalação. Verifique as permissões da pasta.".into(),
        );
    }
    Ok(())
}

fn canonical_game_installation(path: &Path) -> Result<PathBuf, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|_| "A instalação não foi encontrada ou está incompleta.".to_string())?;
    if is_reparse_point(&metadata) || !metadata.is_dir() {
        return Err("A instalação não foi encontrada ou está incompleta.".into());
    }
    let canonical = fs::canonicalize(path)
        .map_err(|_| "A instalação não foi encontrada ou está incompleta.".to_string())?;
    if !is_game_install(&canonical) {
        return Err("A instalação não foi encontrada ou está incompleta.".into());
    }
    Ok(canonical)
}

fn relative_path_inside_install(path: &str, install_dir: &Path) -> Option<PathBuf> {
    fs::canonicalize(path)
        .ok()?
        .strip_prefix(install_dir)
        .ok()
        .map(Path::to_path_buf)
}

fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn copy_installation_to_destination(
    source: &Path,
    destination: &Path,
    destination_parent: &Path,
) -> Result<(), String> {
    let required_space = installation_size(source)?
        .checked_add(DISK_MARGIN)
        .ok_or_else(|| "O tamanho da instalação não é válido.".to_string())?;
    let free_space = available_space(destination_parent)
        .map_err(|_| "Não foi possível verificar o espaço livre no destino.".to_string())?;
    if free_space < required_space {
        return Err("Não há espaço livre suficiente na unidade de destino.".into());
    }

    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let staging = destination_parent.join(format!(
        ".pz-launcher-move-{}-{timestamp}",
        std::process::id()
    ));
    fs::create_dir(&staging)
        .map_err(|_| "Não foi possível criar a pasta temporária no destino.".to_string())?;

    let copy_result = copy_installation_contents(source, &staging);
    if copy_result.is_err() || !is_game_install(&staging) {
        let _ = fs::remove_dir_all(&staging);
        return Err(copy_result.err().unwrap_or_else(|| {
            "A cópia da instalação não passou pela verificação. A original foi mantida.".into()
        }));
    }

    if fs::rename(&staging, destination).is_err() {
        let _ = fs::remove_dir_all(&staging);
        return Err(
            "Não foi possível finalizar a cópia no destino. A instalação original foi mantida."
                .into(),
        );
    }
    Ok(())
}

fn installation_size(path: &Path) -> Result<u64, String> {
    let mut total = 0u64;
    for entry in
        fs::read_dir(path).map_err(|_| "Não foi possível ler a instalação atual.".to_string())?
    {
        let entry = entry.map_err(|_| "Não foi possível ler a instalação atual.".to_string())?;
        let metadata = fs::symlink_metadata(entry.path())
            .map_err(|_| "Não foi possível ler um arquivo da instalação.".to_string())?;
        if is_reparse_point(&metadata) {
            return Err(
                "A instalação contém um link simbólico e não pode ser movida com segurança.".into(),
            );
        }
        let size = if metadata.is_dir() {
            installation_size(&entry.path())?
        } else if metadata.is_file() {
            metadata.len()
        } else {
            return Err("A instalação contém um tipo de arquivo não suportado.".into());
        };
        total = total
            .checked_add(size)
            .ok_or_else(|| "O tamanho da instalação não é válido.".to_string())?;
    }
    Ok(total)
}

fn copy_installation_contents(source: &Path, destination: &Path) -> Result<(), String> {
    for entry in
        fs::read_dir(source).map_err(|_| "Não foi possível ler a instalação atual.".to_string())?
    {
        let entry = entry.map_err(|_| "Não foi possível ler a instalação atual.".to_string())?;
        let source_path = entry.path();
        let destination_path = destination.join(entry.file_name());
        let metadata = fs::symlink_metadata(&source_path)
            .map_err(|_| "Não foi possível ler um arquivo da instalação.".to_string())?;
        if is_reparse_point(&metadata) {
            return Err(
                "A instalação contém um link simbólico e não pode ser movida com segurança.".into(),
            );
        }
        if metadata.is_dir() {
            fs::create_dir(&destination_path).map_err(|_| {
                "Não foi possível criar uma pasta no destino escolhido.".to_string()
            })?;
            copy_installation_contents(&source_path, &destination_path)?;
        } else if metadata.is_file() {
            fs::copy(&source_path, &destination_path).map_err(|_| {
                "Não foi possível copiar todos os arquivos. A instalação original foi mantida."
                    .to_string()
            })?;
        } else {
            return Err("A instalação contém um tipo de arquivo não suportado.".into());
        }
    }
    Ok(())
}

fn is_cross_device_error(error: &std::io::Error) -> bool {
    #[cfg(windows)]
    {
        error.raw_os_error() == Some(17)
    }
    #[cfg(unix)]
    {
        error.raw_os_error() == Some(18)
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = error;
        false
    }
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
    let source = game_archive_source(&app)?;
    let archive_path = if source.file_id == DRIVE_FILE_ID {
        parent.join(".projectzomboid-launcher-download.zip.part")
    } else {
        parent.join(format!(
            ".projectzomboid-launcher-download-{}.zip.part",
            source.file_id
        ))
    };
    let archive_size = google_drive_file_size(&source).await?;
    let mut existing_archive_size = fs::metadata(&archive_path).map(|m| m.len()).unwrap_or(0);
    if existing_archive_size > archive_size {
        let _ = fs::remove_file(&archive_path);
        existing_archive_size = 0;
    }

    let free_space = available_space(parent)
        .map_err(|_| "Não foi possível verificar o espaço livre no disco.".to_string())?;
    let required_space = archive_size
        .saturating_sub(existing_archive_size)
        .saturating_add(ESTIMATED_GAME_SIZE)
        .saturating_add(DISK_MARGIN);
    if free_space < required_space {
        let gigabytes = required_space.div_ceil(1_000_000_000);
        return Err(format!(
            "Libere aproximadamente {gigabytes} GB no disco escolhido e tente novamente."
        ));
    }

    download_archive(&app, &source, archive_size, &archive_path, &cancelled).await?;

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
    notify_game_install_complete(&app);
    Ok(())
}

fn notify_game_install_complete(app: &AppHandle) {
    use tauri_plugin_notification::NotificationExt;

    let is_portuguese = read_settings(app)
        .ok()
        .and_then(|settings| settings.language)
        .is_some_and(|language| language == "pt-BR");
    let (title, body) = if is_portuguese {
        (
            "Instalação concluída",
            "O Project Zomboid está pronto para jogar.",
        )
    } else {
        ("Installation complete", "Project Zomboid is ready to play.")
    };

    let _ = app.notification().builder().title(title).body(body).show();
}

fn notify_mods_install_complete(app: &AppHandle, count: usize) {
    use tauri_plugin_notification::NotificationExt;

    let is_portuguese = read_settings(app)
        .ok()
        .and_then(|settings| settings.language)
        .is_some_and(|language| language == "pt-BR");
    let (title, body) = match (is_portuguese, count) {
        (true, 1) => (
            "Mods instalados",
            "1 mod foi instalado ou atualizado.".to_string(),
        ),
        (true, count) => (
            "Mods instalados",
            format!("{count} mods foram instalados ou atualizados."),
        ),
        (false, 1) => (
            "Mods installed",
            "1 mod was installed or updated.".to_string(),
        ),
        (false, count) => (
            "Mods installed",
            format!("{count} mods were installed or updated."),
        ),
    };

    let _ = app.notification().builder().title(title).body(body).show();
}

async fn install_mods_inner(
    app: AppHandle,
    cancelled: Arc<AtomicBool>,
) -> Result<InstallModsResult, String> {
    let remote = fetch_remote_mods_manifest(&app).await?;
    let mods_dir = user_mods_dir(&app)?;
    let settings = read_settings(&app)?;
    let profile_dir = mods_dir
        .parent()
        .ok_or_else(|| "Não foi possível acessar a pasta de mods do usuário.".to_string())?;
    ensure_directory(profile_dir, "Não foi possível acessar a pasta do usuário.")?;
    cleanup_mod_staging(profile_dir);

    let download_cache = profile_dir.join(".pz-launcher-mod-cache");
    ensure_directory(
        &download_cache,
        "Não foi possível preparar o cache dos mods.",
    )?;
    let staging = mods_staging_path(profile_dir);
    let backup = mods_backup_path(profile_dir);
    let installed_manifest = read_package_manifest(&app);
    let installed_hashes = installed_manifest
        .as_ref()
        .map(|manifest| manifest.archive_hashes.clone())
        .unwrap_or_default();
    let previous_summaries = installed_manifest
        .as_ref()
        .map(|manifest| {
            manifest
                .mods
                .iter()
                .map(|mod_info| (mod_info.folder_name.to_ascii_lowercase(), mod_info.clone()))
                .collect::<BTreeMap<_, _>>()
        })
        .unwrap_or_default();

    let result = async {
        let mut pending_downloads = Vec::new();
        let mut summaries = BTreeMap::new();
        for remote_mod in &remote.mods {
            if cancelled.load(Ordering::Acquire) {
                return Err("Instalação de mods cancelada.".into());
            }
            let key = remote_mod.folder_name.to_ascii_lowercase();
            let previous = previous_summaries.get(&key);
            let expected_summary = previous.cloned().unwrap_or_else(|| ModInstallSummary {
                folder_name: remote_mod.folder_name.clone(),
                id: remote_mod.id.clone(),
                name: remote_mod.name.clone(),
                version: None,
                supported_builds: Vec::new(),
                available_mod_ids: vec![remote_mod.id.clone()],
                active_mod_ids: remote_mod.active_mod_ids.clone(),
            });
            let is_installed =
                package_mods_are_installed(&mods_dir, std::slice::from_ref(&expected_summary))?;
            let has_same_archive = installed_hashes
                .get(&key)
                .is_some_and(|hash| hash.eq_ignore_ascii_case(&remote_mod.sha256));
            let same_activation = previous.is_some_and(|previous| {
                same_mod_ids(&previous.active_mod_ids, &remote_mod.active_mod_ids)
            });
            if has_same_archive && is_installed {
                if let Some(previous) = previous.filter(|previous| {
                    remote_mod.active_mod_ids.iter().all(|id| {
                        let available_ids = if previous.available_mod_ids.is_empty() {
                            std::slice::from_ref(&previous.id)
                        } else {
                            &previous.available_mod_ids
                        };
                        available_ids
                            .iter()
                            .any(|available| available.eq_ignore_ascii_case(id))
                    })
                }) {
                    if same_activation {
                        summaries.insert(key, previous.clone());
                        continue;
                    }
                    let mut updated = previous.clone();
                    updated.active_mod_ids = remote_mod.active_mod_ids.clone();
                    summaries.insert(key, updated);
                    continue;
                }
            }
            pending_downloads.push(remote_mod.clone());
        }

        let total_download = pending_downloads
            .iter()
            .try_fold(0u64, |total, item| total.checked_add(item.archive_size))
            .ok_or_else(|| {
                "O tamanho do download dos mods excede o limite suportado.".to_string()
            })?;
        let free_space = available_space(profile_dir)
            .map_err(|_| "Não foi possível verificar o espaço livre no disco.".to_string())?;
        if total_download > 0 && free_space < total_download.saturating_add(MODS_DISK_MARGIN) {
            return Err("Libere espaço no disco antes de baixar os mods alterados.".into());
        }

        let mut downloaded_parts = Vec::new();
        let mut pending_install = Vec::new();
        let mut downloaded_total = 0u64;
        let mut uncompressed_total = 0u64;
        for remote_mod in pending_downloads {
            let source = google_drive_source_by_id(&remote_mod.file_id)?;
            let archive_path = download_cache.join(format!("{}.zip.part", remote_mod.sha256));
            let progress_base = downloaded_total;
            download_archive_with_progress(
                &source,
                remote_mod.archive_size,
                &archive_path,
                &cancelled,
                |completed, _| {
                    emit_progress(
                        &app,
                        "downloading",
                        progress_base.saturating_add(completed),
                        total_download,
                    );
                },
            )
            .await?;
            downloaded_total = downloaded_total.saturating_add(remote_mod.archive_size);

            let hash_path = archive_path.clone();
            let actual_hash = tokio::task::spawn_blocking(move || hash_file(&hash_path))
                .await
                .map_err(|_| "Não foi possível validar o download de um mod.".to_string())??;
            if !actual_hash.eq_ignore_ascii_case(&remote_mod.sha256) {
                let _ = fs::remove_file(&archive_path);
                return Err(
                    "O Drive ainda está sincronizando os mods. Aguarde um pouco e tente novamente."
                        .into(),
                );
            }

            let inspect_path = archive_path.clone();
            let package = tokio::task::spawn_blocking(move || inspect_mod_archive(&inspect_path))
                .await
                .map_err(|_| "Não foi possível conferir um ZIP de mod.".to_string())??;
            if package.mods.len() != 1
                || !package.mods[0]
                    .folder_name
                    .eq_ignore_ascii_case(&remote_mod.folder_name)
            {
                return Err(format!(
                    "O ZIP de {} não corresponde ao manifesto da pasta.",
                    remote_mod.folder_name
                ));
            }
            uncompressed_total = uncompressed_total
                .checked_add(package.total_uncompressed_size)
                .ok_or_else(|| {
                    "O tamanho extraído dos mods excede o limite suportado.".to_string()
                })?;
            let mut summary = package.mods.into_iter().next().unwrap();
            if remote_mod.active_mod_ids.iter().any(|id| {
                !summary
                    .available_mod_ids
                    .iter()
                    .any(|available| available.eq_ignore_ascii_case(id))
            }) {
                return Err(format!(
                    "O manifesto seleciona uma variante que não existe no ZIP de {}.",
                    remote_mod.folder_name
                ));
            }
            summary.active_mod_ids = remote_mod.active_mod_ids.clone();
            summaries.insert(remote_mod.folder_name.to_ascii_lowercase(), summary.clone());
            pending_install.push((archive_path.clone(), summary));
            downloaded_parts.push(archive_path);
        }

        if cancelled.load(Ordering::Acquire) {
            return Err("Instalação de mods cancelada.".into());
        }
        let free_space = available_space(profile_dir)
            .map_err(|_| "Não foi possível verificar o espaço livre no disco.".to_string())?;
        if uncompressed_total > 0
            && free_space < uncompressed_total.saturating_add(MODS_DISK_MARGIN)
        {
            let gigabytes = uncompressed_total
                .saturating_add(MODS_DISK_MARGIN)
                .div_ceil(1_000_000_000);
            return Err(format!(
                "Libere aproximadamente {gigabytes} GB no disco e tente novamente."
            ));
        }

        let mods = remote
            .mods
            .iter()
            .map(|item| {
                summaries
                    .get(&item.folder_name.to_ascii_lowercase())
                    .cloned()
                    .or_else(|| {
                        previous_summaries
                            .get(&item.folder_name.to_ascii_lowercase())
                            .cloned()
                    })
                    .ok_or_else(|| {
                        format!("Não foi possível identificar o mod {}.", item.folder_name)
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;

        if !pending_install.is_empty() {
            ensure_directory(&mods_dir, "Não foi possível acessar a pasta de mods.")?;
            fs::create_dir(&staging)
                .map_err(|_| "Não foi possível preparar a instalação dos mods.".to_string())?;
            let staging_for_extract = staging.clone();
            let install_for_extract = pending_install.clone();
            let cancelled_for_extract = cancelled.clone();
            let app_for_extract = app.clone();
            let extraction_total = uncompressed_total.max(1);
            let extraction = tokio::task::spawn_blocking(move || {
                let mut completed_base = 0u64;
                for (archive, summary) in &install_for_extract {
                    if cancelled_for_extract.load(Ordering::Acquire) {
                        return Err("Instalação de mods cancelada.".to_string());
                    }
                    let package = inspect_mod_archive(archive)?;
                    extract_mod_archive(
                        archive,
                        &staging_for_extract,
                        std::slice::from_ref(summary),
                        &cancelled_for_extract,
                        |completed, _| {
                            emit_progress(
                                &app_for_extract,
                                "extracting",
                                completed_base.saturating_add(completed),
                                extraction_total,
                            );
                        },
                    )?;
                    completed_base = completed_base.saturating_add(package.total_uncompressed_size);
                }
                Ok(())
            })
            .await
            .map_err(|_| "A extração dos mods foi interrompida inesperadamente.".to_string())?;
            extraction?;

            let changed_mods = pending_install
                .iter()
                .map(|(_, summary)| summary.clone())
                .collect::<Vec<_>>();
            install_staged_mods(
                &staging,
                &mods_dir,
                &backup,
                &changed_mods,
                |completed, total| emit_progress(&app, "installing", completed, total),
            )?;
        }

        let archive_hashes = remote
            .mods
            .iter()
            .map(|item| (item.folder_name.to_ascii_lowercase(), item.sha256.clone()))
            .collect();
        let package_manifest_saved = write_package_manifest(
            &app,
            &mods,
            Some(remote.fingerprint.clone()),
            archive_hashes,
        )
        .is_ok();
        let lua_dir = user_lua_dir(&app)?;
        let (active_mods_updated, active_mod_count, active_mods_error) =
            activate_package_mods(&settings, &mods_dir, &lua_dir, &mods);
        emit_progress(&app, "complete", mods.len() as u64, mods.len() as u64);
        Ok((
            InstallModsResult {
                mods,
                package_manifest_saved,
                active_mods_updated,
                active_mod_count,
                active_mods_error,
            },
            downloaded_parts,
        ))
    }
    .await;

    if staging.exists() {
        let _ = fs::remove_dir_all(&staging);
    }
    match result {
        Ok((install_result, downloaded_parts)) => {
            let downloaded_count = downloaded_parts.len();
            for archive in downloaded_parts {
                let _ = fs::remove_file(archive);
            }
            if downloaded_count > 0 {
                notify_mods_install_complete(&app, downloaded_count);
            }
            Ok(install_result)
        }
        Err(error) => Err(error),
    }
}

async fn fetch_remote_mods_manifest(app: &AppHandle) -> Result<RemoteModsManifest, String> {
    let api_key = option_env!("GOOGLE_DRIVE_API_KEY")
        .filter(|key| !key.trim().is_empty())
        .ok_or_else(|| {
            "Esta versão não tem uma chave da API do Google Drive configurada.".to_string()
        })?;
    let folder_id = mods_drive_folder_id(app)?;
    let files = list_public_drive_folder(&folder_id, api_key).await?;
    let manifests = files
        .iter()
        .filter(|file| {
            file.name == "manifest.json" && file.mime_type != "application/vnd.google-apps.folder"
        })
        .collect::<Vec<_>>();
    let manifest_file = match manifests.as_slice() {
        [manifest] => *manifest,
        [] => {
            return Err(
                "O manifesto ainda não foi sincronizado para a pasta pública do Drive.".into(),
            );
        }
        _ => return Err("Há mais de um manifest.json na pasta pública do Drive.".into()),
    };
    let manifest_size = manifest_file
        .size
        .as_deref()
        .and_then(|size| size.parse::<u64>().ok())
        .ok_or_else(|| "O Drive não informou o tamanho do manifesto.".to_string())?;
    if manifest_size == 0 || manifest_size > MAX_REMOTE_MANIFEST_SIZE {
        return Err("O manifesto do Drive está vazio ou é grande demais.".into());
    }

    let source = google_drive_source_by_id(&manifest_file.id)?;
    let client = drive_client()?;
    let response = google_drive_get(&client, &source, None).await?;
    if !response.status().is_success() || is_html_response(&response) {
        return Err("Não foi possível baixar o manifesto da pasta pública do Drive.".into());
    }
    let bytes = read_limited_response(
        response,
        MAX_REMOTE_MANIFEST_SIZE,
        "Não foi possível ler o manifesto da pasta pública do Drive.",
    )
    .await?;
    if bytes.is_empty()
        || bytes.len() as u64 != manifest_size
        || bytes.len() as u64 > MAX_REMOTE_MANIFEST_SIZE
    {
        return Err(
            "O manifesto do Drive ainda está sendo sincronizado. Tente novamente em instantes."
                .into(),
        );
    }
    let fingerprint = sha256_hex(&bytes);
    let manifest: DistributionManifest = serde_json::from_slice(&bytes)
        .map_err(|_| "O manifesto da pasta pública do Drive é inválido.".to_string())?;
    if manifest.version != 1 {
        return Err("A versão do manifesto da pasta pública não é compatível.".into());
    }

    let mut folders = HashSet::new();
    let mut names = HashSet::new();
    let mut mods = Vec::with_capacity(manifest.mods.len());
    for item in manifest.mods {
        let folder_key = item.folder_name.to_ascii_lowercase();
        let archive_key = item.archive_file.to_ascii_lowercase();
        let mut activation_ids = HashSet::new();
        if !is_safe_mod_folder_name(&item.folder_name)
            || !is_safe_distribution_file_name(&item.archive_file)
            || !item
                .archive_file
                .eq_ignore_ascii_case(&format!("{}.zip", item.folder_name))
            || !is_sha256_hex(&item.sha256)
            || item.archive_size == 0
            || !folders.insert(folder_key)
            || !names.insert(archive_key)
            || item.active_mod_ids.iter().any(|id| {
                id.trim().is_empty()
                    || id.chars().any(char::is_control)
                    || !activation_ids.insert(id.to_ascii_lowercase())
            })
        {
            return Err("O manifesto contém nomes ou hashes de mods inválidos.".into());
        }
        let matches = files
            .iter()
            .filter(|file| {
                file.name == item.archive_file
                    && file.mime_type != "application/vnd.google-apps.folder"
            })
            .collect::<Vec<_>>();
        let file = match matches.as_slice() {
            [file] => *file,
            [] => {
                return Err(format!(
                    "O ZIP de {} ainda não chegou ao Drive. Tente novamente em instantes.",
                    item.folder_name
                ));
            }
            _ => {
                return Err(format!(
                    "Há arquivos duplicados para o mod {} na pasta do Drive.",
                    item.folder_name
                ));
            }
        };
        let remote_size = file
            .size
            .as_deref()
            .and_then(|size| size.parse::<u64>().ok())
            .ok_or_else(|| {
                format!(
                    "O Drive não informou o tamanho do ZIP de {}.",
                    item.folder_name
                )
            })?;
        if remote_size != item.archive_size {
            return Err(format!(
                "O ZIP de {} ainda está sendo sincronizado. Tente novamente em instantes.",
                item.folder_name
            ));
        }
        let active_mod_ids = if item.active_mod_ids.is_empty() {
            vec![item.id.clone()]
        } else {
            item.active_mod_ids
        };
        mods.push(RemoteModArchive {
            folder_name: item.folder_name,
            archive_size: item.archive_size,
            sha256: item.sha256,
            id: item.id,
            name: item.name,
            active_mod_ids,
            file_id: file.id.clone(),
        });
    }
    Ok(RemoteModsManifest { fingerprint, mods })
}

async fn list_public_drive_folder(
    folder_id: &str,
    api_key: &str,
) -> Result<Vec<DriveFile>, String> {
    let client = drive_client()?;
    let query = format!("'{folder_id}' in parents and trashed = false");
    let mut files = Vec::new();
    let mut page_token: Option<String> = None;
    let mut seen_page_tokens = HashSet::new();
    loop {
        let mut request = client
            .get("https://www.googleapis.com/drive/v3/files")
            .query(&[
                ("q", query.as_str()),
                ("fields", "nextPageToken,files(id,name,mimeType,size)"),
                ("pageSize", "1000"),
            ])
            .header("x-goog-api-key", api_key);
        if let Some(token) = &page_token {
            request = request.query(&[("pageToken", token.as_str())]);
        }
        let response = request
            .send()
            .await
            .map_err(|_| "Não foi possível acessar a pasta pública do Google Drive.".to_string())?;
        if !response.status().is_success() {
            return Err("Não foi possível listar a pasta pública. Confira o compartilhamento e a chave da API do Drive.".into());
        }
        let bytes = read_limited_response(
            response,
            MAX_DRIVE_LIST_RESPONSE_SIZE,
            "O Google Drive retornou uma lista incompleta ou grande demais.",
        )
        .await?;
        let page: DriveFileList = serde_json::from_slice(&bytes)
            .map_err(|_| "O Google Drive retornou uma lista inválida.".to_string())?;
        files.extend(page.files);
        if files.len() > MAX_REMOTE_DRIVE_FILES {
            return Err("A pasta do Drive contém itens demais para processar.".into());
        }
        page_token = page.next_page_token;
        if page_token
            .as_ref()
            .is_some_and(|token| !seen_page_tokens.insert(token.clone()))
        {
            return Err("O Google Drive retornou uma paginação inválida.".into());
        }
        if page_token.is_none() {
            break;
        }
    }
    Ok(files)
}

async fn read_limited_response(
    response: Response,
    max_size: u64,
    error_message: &str,
) -> Result<Vec<u8>, String> {
    if response
        .content_length()
        .is_some_and(|size| size > max_size)
    {
        return Err(error_message.into());
    }

    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| error_message.to_string())?;
        if bytes.len().saturating_add(chunk.len()) as u64 > max_size {
            return Err(error_message.into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn drive_client() -> Result<Client, String> {
    Client::builder()
        .user_agent("ProjectZomboidLauncher/1.0")
        .connect_timeout(Duration::from_secs(25))
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|_| "Não foi possível iniciar a conexão com o Google Drive.".to_string())
}

fn is_safe_distribution_file_name(name: &str) -> bool {
    Path::new(name).components().count() == 1
        && Path::new(name).file_name().and_then(|part| part.to_str()) == Some(name)
        && name.to_ascii_lowercase().ends_with(".zip")
        && !name.chars().any(|character| character.is_control())
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn hash_file(path: &Path) -> Result<String, String> {
    let mut file =
        File::open(path).map_err(|_| "Não foi possível validar o ZIP baixado.".to_string())?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 1024 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|_| "Não foi possível validar o ZIP baixado.".to_string())?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn inspect_mod_archive(path: &Path) -> Result<ModPackage, String> {
    let file =
        File::open(path).map_err(|_| "Não foi possível abrir o pacote de mods.".to_string())?;
    let mut archive = ZipArchive::new(file)
        .map_err(|_| "O pacote de mods está incompleto ou não é compatível.".to_string())?;
    let mut total_uncompressed_size = 0u64;
    let mut seen_paths = HashSet::new();
    let mut mods: BTreeMap<String, (ModInfoLocation, ModInstallSummary)> = BTreeMap::new();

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

        let Some((folder_name, location)) = mod_info_root(&relative_path) else {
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
        let mut summary = parse_mod_info(&metadata, folder_name);
        let key = summary.folder_name.to_ascii_lowercase();

        if let Some((current_location, current_summary)) = mods.get_mut(&key) {
            let mut available_mod_ids = current_summary.available_mod_ids.clone();
            for variant_id in &summary.available_mod_ids {
                if !available_mod_ids
                    .iter()
                    .any(|current| current.eq_ignore_ascii_case(variant_id))
                {
                    available_mod_ids.push(variant_id.clone());
                }
            }
            if let Some(build) = location.build_name() {
                if !current_summary.supported_builds.contains(&build) {
                    current_summary.supported_builds.push(build);
                    current_summary.supported_builds.sort();
                }
            }
            if prefers_mod_info(&location, current_location) {
                summary.supported_builds = current_summary.supported_builds.clone();
                summary.available_mod_ids = available_mod_ids;
                summary.active_mod_ids = vec![summary.id.clone()];
                *current_location = location;
                *current_summary = summary;
            } else {
                current_summary.available_mod_ids = available_mod_ids;
            }
        } else {
            summary.supported_builds = location.build_name().into_iter().collect();
            mods.insert(key, (location, summary));
        }
    }

    let mods = mods
        .into_values()
        .map(|(_, mut summary)| {
            summary.active_mod_ids = vec![summary.id.clone()];
            summary
        })
        .collect::<Vec<_>>();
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

fn mod_info_root(path: &Path) -> Option<(String, ModInfoLocation)> {
    let components = path
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(value) => value.to_str(),
            _ => None,
        })
        .collect::<Vec<_>>();

    let (folder, location) = components.split_first()?;
    Some(((*folder).to_string(), mod_info_location(location)?))
}

fn mod_info_location(components: &[&str]) -> Option<ModInfoLocation> {
    match components {
        [file] if file.eq_ignore_ascii_case("mod.info") => Some(ModInfoLocation {
            priority: 1,
            version: None,
        }),
        [common, file]
            if common.eq_ignore_ascii_case("common") && file.eq_ignore_ascii_case("mod.info") =>
        {
            Some(ModInfoLocation {
                priority: 0,
                version: None,
            })
        }
        [version, file] if is_version_folder(version) && file.eq_ignore_ascii_case("mod.info") => {
            Some(ModInfoLocation {
                priority: 3,
                version: Some((*version).to_string()),
            })
        }
        [version, common, file]
            if is_version_folder(version)
                && common.eq_ignore_ascii_case("common")
                && file.eq_ignore_ascii_case("mod.info") =>
        {
            Some(ModInfoLocation {
                priority: 2,
                version: Some((*version).to_string()),
            })
        }
        _ => None,
    }
}

impl ModInfoLocation {
    fn build_name(&self) -> Option<String> {
        self.version
            .as_deref()
            .and_then(|version| version.split('.').next())
            .map(str::to_string)
    }
}

fn prefers_mod_info(candidate: &ModInfoLocation, current: &ModInfoLocation) -> bool {
    if candidate.priority != current.priority {
        return candidate.priority < current.priority;
    }

    match (&candidate.version, &current.version) {
        (Some(candidate), Some(current)) => compare_version_paths(candidate, current).is_gt(),
        (Some(_), None) => true,
        _ => false,
    }
}

fn compare_version_paths(left: &str, right: &str) -> std::cmp::Ordering {
    let left = left
        .split('.')
        .map(|part| part.parse::<u32>().unwrap_or_default())
        .collect::<Vec<_>>();
    let right = right
        .split('.')
        .map(|part| part.parse::<u32>().unwrap_or_default())
        .collect::<Vec<_>>();
    left.cmp(&right)
}

fn is_version_folder(value: &str) -> bool {
    value
        .chars()
        .next()
        .is_some_and(|first| first.is_ascii_digit())
        && value
            .chars()
            .all(|character| character.is_ascii_digit() || character == '.')
}

fn is_mlos_version_folder(value: &str) -> bool {
    !value.is_empty()
        && value.split('.').all(|part| {
            !part.is_empty() && part.chars().all(|character| character.is_ascii_digit())
        })
}

fn is_safe_mod_folder_name(name: &str) -> bool {
    if name.is_empty()
        || name.trim_end_matches([' ', '.']) != name
        || name
            .chars()
            .any(|character| character.is_control() || "<>:\"|?*/\\".contains(character))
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

fn parse_mod_info(contents: &str, folder_name: String) -> ModInstallSummary {
    let fields = parse_mod_info_fields(contents);
    let id = fields.id.unwrap_or_else(|| folder_name.clone());
    ModInstallSummary {
        folder_name,
        id: id.clone(),
        name: fields.name.unwrap_or_else(|| id.clone()),
        version: fields.version,
        supported_builds: Vec::new(),
        available_mod_ids: vec![id.clone()],
        active_mod_ids: vec![id],
    }
}

fn parse_mod_info_fields(contents: &str) -> ModInfoFields {
    let mut fields = ModInfoFields::default();
    for line in contents.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match key.trim().to_ascii_lowercase().as_str() {
            "id" => fields.id = Some(value.to_string()),
            "name" => fields.name = Some(value.to_string()),
            "modversion" => fields.version = Some(value.to_string()),
            "poster" => fields.poster = Some(value.to_string()),
            "icon" => fields.icon = Some(value.to_string()),
            "category" => fields.category = Some(value.to_string()),
            "require" => fields.require.extend(parse_mod_id_list(value)),
            "loadafter" | "loadmodafter" => fields.load_mod_after.extend(parse_mod_id_list(value)),
            "loadbefore" | "loadmodbefore" => {
                fields.load_mod_before.extend(parse_mod_id_list(value))
            }
            "loadfirst" => fields.load_first = Some(value.to_string()),
            "loadlast" => fields.load_last = Some(value.to_string()),
            _ => {}
        }
    }

    fields
}

fn parse_mod_id_list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .collect()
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
    source: &GoogleDriveSource,
    expected_size: u64,
    archive_path: &Path,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    download_archive_with_progress(
        source,
        expected_size,
        archive_path,
        cancelled,
        |completed, total| emit_progress(app, "downloading", completed, total),
    )
    .await
}

async fn download_archive_with_progress<F>(
    source: &GoogleDriveSource,
    expected_size: u64,
    archive_path: &Path,
    cancelled: &AtomicBool,
    mut on_progress: F,
) -> Result<(), String>
where
    F: FnMut(u64, u64),
{
    let mut offset = fs::metadata(archive_path).map(|m| m.len()).unwrap_or(0);
    if offset > expected_size {
        let _ = fs::remove_file(archive_path);
        offset = 0;
    }
    if offset == expected_size {
        on_progress(expected_size, expected_size);
        return Ok(());
    }

    let client = Client::builder()
        .user_agent("ProjectZomboidLauncher/1.0")
        .connect_timeout(Duration::from_secs(25))
        .build()
        .map_err(|_| "Não foi possível iniciar o download.".to_string())?;

    let range = (offset > 0).then(|| format!("bytes={offset}-"));
    let response = google_drive_get(&client, source, range.as_deref()).await?;

    if response.status() == StatusCode::RANGE_NOT_SATISFIABLE && offset == expected_size {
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
        if start != offset || total != expected_size {
            return Err("O arquivo no Google Drive mudou ou o download está incompleto.".into());
        }
    } else if response.status() == StatusCode::OK {
        append = false;
        offset = 0;
        if response
            .content_length()
            .is_some_and(|length| length != expected_size)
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
    on_progress(completed, expected_size);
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
            on_progress(completed, expected_size);
            last_update = Instant::now();
        }
    }
    file.flush()
        .await
        .map_err(|_| "Não foi possível concluir o arquivo baixado.".to_string())?;

    let actual_size = fs::metadata(archive_path)
        .map_err(|_| "Não foi possível verificar o ZIP baixado.".to_string())?
        .len();
    if actual_size != expected_size {
        return Err("O download ainda não terminou. Tente novamente para continuar.".into());
    }

    on_progress(expected_size, expected_size);
    Ok(())
}

fn is_html_response(response: &Response) -> bool {
    response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.contains("text/html"))
}

async fn google_drive_get(
    client: &Client,
    source: &GoogleDriveSource,
    range: Option<&str>,
) -> Result<Response, String> {
    let mut request = client.get(source.download_url.clone());
    if let Some(range) = range {
        request = request.header(RANGE, range);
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
        let confirmed_url = parse_confirmation_url(&html, &source.file_id)?;
        let mut confirmed_request = client.get(confirmed_url);
        if let Some(range) = range {
            confirmed_request = confirmed_request.header(RANGE, range);
        }
        response = confirmed_request
            .send()
            .await
            .map_err(|_| "Não foi possível iniciar o download do Google Drive.".to_string())?;
    }

    Ok(response)
}

async fn google_drive_file_size(source: &GoogleDriveSource) -> Result<u64, String> {
    let client = Client::builder()
        .user_agent("ProjectZomboidLauncher/1.0")
        .connect_timeout(Duration::from_secs(25))
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|_| "Não foi possível verificar o tamanho do arquivo.".to_string())?;
    let response = google_drive_get(&client, source, Some("bytes=0-0")).await?;
    if !response.status().is_success() || is_html_response(&response) {
        return Err("Não foi possível verificar o arquivo no Google Drive.".into());
    }

    let size = if response.status() == StatusCode::PARTIAL_CONTENT {
        let content_range = response
            .headers()
            .get(CONTENT_RANGE)
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| "O Google Drive enviou um tamanho de arquivo inválido.".to_string())?;
        let (start, total) = parse_content_range(content_range)
            .ok_or_else(|| "O Google Drive enviou um tamanho de arquivo inválido.".to_string())?;
        if start != 0 {
            return Err("O Google Drive enviou uma resposta incompleta.".into());
        }
        total
    } else {
        response.content_length().unwrap_or(0)
    };

    if size == 0 {
        return Err("O Google Drive não informou o tamanho do arquivo.".into());
    }
    Ok(size)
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
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            app.handle()
                .plugin(tauri_plugin_updater::Builder::new().build())?;
            Ok(())
        })
        .manage(InstallControl::default())
        .invoke_handler(tauri::generate_handler![
            ensure_community_server_for_user,
            get_status,
            get_running_game_processes,
            force_stop_game,
            get_mods_path,
            open_configured_folder,
            get_launcher_settings,
            set_launcher_language,
            get_launcher_release_notes,
            set_mod_activation_options,
            set_auto_sort_mod_load_order,
            set_close_launcher_on_game_start,
            set_no_steam_mode,
            set_launch_via_steam,
            set_launch_integration_enabled,
            dismiss_missing_integrations_prompt,
            install_launch_integration,
            set_launcher_font_size,
            close_launcher,
            set_mods_dir,
            set_steam_install_dir,
            set_launch_script,
            set_game_archive_url,
            set_mods_folder_url,
            get_installed_mods,
            get_workshop_mods,
            get_workshop_mod_thumbnail,
            prepare_workshop_mod_import,
            install_workshop_mods,
            activate_mod_preset,
            check_mods_package_update,
            get_installed_mod_thumbnail,
            remove_installed_mods,
            set_install_dir,
            move_game_installation,
            delete_game_installation,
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
    fn server_favorites_initialize_both_databases_without_duplicates() {
        let directory = temp_test_dir("server-favorites-new");
        ensure_community_server(&directory).unwrap();
        ensure_community_server(&directory).unwrap();
        let database_dir = directory.join("Zomboid/db");
        for name in ["ServerList.db", "ServerListSteam.db"] {
            let connection = Connection::open(database_dir.join(name)).unwrap();
            let server: (String, String, u16, String) = connection
                .query_row(
                    "SELECT name, ip, port, serverPassword FROM server",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .unwrap();
            assert_eq!(
                server,
                (
                    COMMUNITY_SERVER_NAME.into(),
                    COMMUNITY_SERVER_HOST.into(),
                    COMMUNITY_SERVER_PORT,
                    COMMUNITY_SERVER_PASSWORD.into()
                )
            );
            let counts: (i64, i64) = connection
                .query_row(
                    "SELECT (SELECT count(*) FROM server), (SELECT count(*) FROM account)",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(counts, (1, 0));
        }
        assert_eq!(fs::read_dir(database_dir).unwrap().count(), 2);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn server_favorite_repairs_missing_accounts_with_consistent_wal_backup() {
        let directory = temp_test_dir("server-favorites-repair");
        let path = directory.join("ServerList.db");
        ensure_server_favorite(&path).unwrap();
        let connection = Connection::open(&path).unwrap();
        connection
            .execute_batch(
                "PRAGMA journal_mode=WAL;
             PRAGMA wal_autocheckpoint=0;
             DROP TABLE account;
             INSERT INTO server (id, name, ip, port, serverPassword, icon)
             VALUES (42, 'Meu favorito', 'example.invalid', 12345, 'test-password', X'010203');
             UPDATE server SET name = 'Nome personalizado', serverPassword = 'custom-password'
             WHERE ip = 'maeiro.ddns.net';",
            )
            .unwrap();

        ensure_server_favorite(&path).unwrap();
        ensure_server_favorite(&path).unwrap();

        let count: i64 = connection
            .query_row("SELECT count(*) FROM account", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
        let favorite: (String, String, Vec<u8>) = connection
            .query_row(
                "SELECT name, serverPassword, icon FROM server WHERE id = 42",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            favorite,
            ("Meu favorito".into(), "test-password".into(), vec![1, 2, 3])
        );
        let community: (String, String) = connection
            .query_row(
                "SELECT name, serverPassword FROM server WHERE ip = 'maeiro.ddns.net'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            community,
            ("Nome personalizado".into(), "custom-password".into())
        );
        let backups: Vec<_> = fs::read_dir(&directory)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|extension| extension == "bak"))
            .collect();
        assert_eq!(backups.len(), 1);
        let backup = Connection::open(&backups[0]).unwrap();
        let counts: (i64, i64) = backup
            .query_row(
                "SELECT (SELECT count(*) FROM server),
             (SELECT count(*) FROM sqlite_master WHERE name = 'account')",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(counts, (2, 0));
        let backup_icon: Vec<u8> = backup
            .query_row("SELECT icon FROM server WHERE id = 42", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(backup_icon, vec![1, 2, 3]);
        drop(backup);
        drop(connection);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn server_favorite_preserves_accounts_and_existing_schema() {
        let directory = temp_test_dir("server-favorites-accounts");
        let path = directory.join("ServerListSteam.db");
        ensure_server_favorite(&path).unwrap();
        let connection = Connection::open(&path).unwrap();
        connection
            .execute_batch(
                "ALTER TABLE account ADD COLUMN futureSetting TEXT;
             INSERT INTO account (id, serverId, username, password, timePlayed, futureSetting)
             VALUES (7, 1, 'test-user', 'test-password', 1234, 'preserve');",
            )
            .unwrap();
        ensure_server_favorite(&path).unwrap();
        let account: (String, String, i64, String) = connection
            .query_row(
                "SELECT username, password, timePlayed, futureSetting FROM account WHERE id = 7",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            account,
            (
                "test-user".into(),
                "test-password".into(),
                1234,
                "preserve".into()
            )
        );
        drop(connection);
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn server_favorite_rolls_back_failed_repair_and_preserves_corrupt_files() {
        let directory = temp_test_dir("server-favorites-invalid");
        let path = directory.join("ServerList.db");
        let connection = Connection::open(&path).unwrap();
        connection
            .execute_batch("CREATE TABLE server (id INTEGER PRIMARY KEY);")
            .unwrap();
        assert!(ensure_server_favorite(&path).is_err());
        let count: i64 = connection
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name = 'account'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
        drop(connection);
        let corrupt = directory.join("ServerListSteam.db");
        fs::write(&corrupt, b"invalid database bytes").unwrap();
        assert!(ensure_server_favorite(&corrupt).is_err());
        assert_eq!(fs::read(&corrupt).unwrap(), b"invalid database bytes");
        fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn steam_disabled_integrations_remove_stale_local_wrapper() {
        let old = r#""C:\WINDOWS\System32\conhost.exe" --headless "C:\Users\Maeiro\Games\ProjectZomboid\pzopt-launch.cmd" %command% -agentlib:zbNative -- -nosteam"#;
        let integrations = LaunchIntegrationDetection {
            pz_optimization: true,
            zombie_buddy: true,
        };
        let disabled = LaunchIntegrationPreferences::default();
        let path = Path::new(r"D:\SteamLibrary\steamapps\common\ProjectZomboid");
        assert_eq!(
            compose_steam_launch_options(old, path, integrations, disabled, false).unwrap(),
            ""
        );
        assert_eq!(
            compose_steam_launch_options(
                &format!("{old} -debug"),
                path,
                integrations,
                disabled,
                false
            )
            .unwrap(),
            "-debug"
        );
        let enabled = compose_steam_launch_options(
            old,
            path,
            integrations,
            LaunchIntegrationPreferences {
                pz_optimization: true,
                zombie_buddy: true,
            },
            false,
        )
        .unwrap();
        assert!(
            enabled.contains(r"D:\SteamLibrary\steamapps\common\ProjectZomboid\pzopt-launch.cmd")
        );
        assert!(!enabled.contains(r"C:\Users\Maeiro\Games"));
        assert!(!enabled.contains("-nosteam"));
        assert!(enabled.ends_with("-agentlib:zbNative --"));

        let pzopt_only = compose_steam_launch_options(
            old,
            path,
            integrations,
            LaunchIntegrationPreferences {
                pz_optimization: true,
                zombie_buddy: false,
            },
            false,
        )
        .unwrap();
        assert!(pzopt_only.contains("pzopt-launch.cmd"));
        assert!(!pzopt_only.contains("-agentlib:zbNative"));

        let zombie_buddy_only = compose_steam_launch_options(
            old,
            path,
            integrations,
            LaunchIntegrationPreferences {
                pz_optimization: false,
                zombie_buddy: true,
            },
            false,
        )
        .unwrap();
        assert!(!zombie_buddy_only.contains("pzopt-launch.cmd"));
        assert!(zombie_buddy_only.ends_with("-agentlib:zbNative --"));
    }

    #[cfg(windows)]
    #[test]
    fn steam_clearing_launch_options_preserves_other_app_settings() {
        let config = "\"UserLocalConfigStore\"\n{\n\"Software\"\n{\n\"Valve\"\n{\n\"Steam\"\n{\n\"apps\"\n{\n\"108600\"\n{\n\"LaunchOptions\" \"old wrapper\"\n\"LastPlayed\" \"123\"\n}\n\"730\"\n{\n\"LaunchOptions\" \"-debug\"\n}\n}\n}\n}\n}\n}\n";
        let updated = set_vdf_launch_options(config, "").unwrap();
        assert_eq!(vdf_launch_options(&updated).unwrap(), "");
        assert_eq!(updated, config.replace("\"old wrapper\"", "\"\""));
    }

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
    fn mods_drive_folder_url_parses_folder_identity() {
        assert_eq!(
            google_drive_folder_id(MODS_DRIVE_FOLDER_URL).unwrap(),
            MODS_DRIVE_FOLDER_ID
        );
        assert!(google_drive_folder_id(DRIVE_DOWNLOAD_URL).is_err());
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
