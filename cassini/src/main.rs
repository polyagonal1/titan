//Info at EOF
use dialoguer::{Confirm, Select};
use reqwest::blocking::Client;
use semver::Version;
use serde::{Deserialize, Serialize};

use std::{
    collections::HashMap,
    env,
    error::Error,
    fs::{self, File},
    io::{self, Cursor},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use zip::ZipArchive;

type AppResult<T> = Result<T, Box<dyn Error>>;

// ============================================================
// CONFIGURATION
// ============================================================

#[derive(Debug, Deserialize)]
struct Config {
    repository: String,
    software: Vec<Software>,
}

#[derive(Debug, Deserialize, Clone)]
struct Software {
    id: String,
    name: String,
    description: String,
    tag_prefix: String,
    asset_patterns: HashMap<String, String>,
    bin_path: String,
}

// ============================================================
// GITHUB STRUCTURES
// ============================================================

#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    name: Option<String>,
    draft: bool,
    prerelease: bool,
    assets: Vec<GithubAsset>,
}

#[derive(Debug, Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
}

// ============================================================
// VERSION INFORMATION
// ============================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AvailableVersion {
    version: Version,
    tag: String,
    display_name: String,
    download_url: String,
}

type VersionCache = HashMap<String, Vec<AvailableVersion>>;

// ============================================================
// INSTALLATION DATABASE
// ============================================================

#[derive(Debug, Serialize, Deserialize, Default)]
struct InstallationDatabase {
    installations: Vec<InstalledSoftware>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
struct InstalledSoftware {
    id: String,
    version: String,
    install_path: String,
    bin_path: String,
}

// ============================================================
// PATHS
// ============================================================

fn get_config_path() -> AppResult<PathBuf> {
    let executable = env::current_exe()?;

    let executable_directory = executable
        .parent()
        .ok_or("Could not find executable directory")?;

    let executable_config = executable_directory.join("cassini.json");

    if executable_config.exists() {
        return Ok(executable_config);
    }

    let current_config = env::current_dir()?.join("cassini.json");

    if current_config.exists() {
        return Ok(current_config);
    }

    Err("Could not find cassini.json".into())
}

fn get_data_directory() -> AppResult<PathBuf> {
    let local_app_data = env::var("LOCALAPPDATA")
        .map_err(|_| "Could not locate LOCALAPPDATA")?;

    let directory = PathBuf::from(local_app_data)
        .join("Cassini");

    fs::create_dir_all(&directory)?;

    Ok(directory)
}

fn get_install_directory(id: &str) -> AppResult<PathBuf> {
    let local_app_data = env::var("LOCALAPPDATA")
        .map_err(|_| "Could not locate LOCALAPPDATA")?;

    Ok(PathBuf::from(local_app_data)
        .join("Programs")
        .join("Cassini")
        .join(id))
}

fn get_database_path() -> AppResult<PathBuf> {
    Ok(get_data_directory()?.join("installations.json"))
}

fn get_version_cache_path() -> AppResult<PathBuf> {
    Ok(get_data_directory()?.join("versions.json"))
}

// ============================================================
// CONFIGURATION LOADING
// ============================================================

fn load_config() -> AppResult<Config> {
    let path = get_config_path()?;
    let contents = fs::read_to_string(path)?;

    let config: Config = serde_json::from_str(&contents)?;

    Ok(config)
}

// ============================================================
// INSTALLATION DATABASE
// ============================================================

fn load_database() -> AppResult<InstallationDatabase> {
    let path = get_database_path()?;

    if !path.exists() {
        return Ok(InstallationDatabase::default());
    }

    let contents = fs::read_to_string(path)?;

    Ok(serde_json::from_str(&contents)?)
}

fn save_database(
    database: &InstallationDatabase,
) -> AppResult<()> {
    let path = get_database_path()?;

    let contents = serde_json::to_string_pretty(database)?;

    fs::write(path, contents)?;

    Ok(())
}

// ============================================================
// VERSION CACHE
// ============================================================

fn load_version_cache() -> AppResult<VersionCache> {
    let path = get_version_cache_path()?;

    let contents = fs::read_to_string(path)?;

    Ok(serde_json::from_str(&contents)?)
}

fn save_version_cache(
    cache: &VersionCache,
) -> AppResult<()> {
    let path = get_version_cache_path()?;

    let contents = serde_json::to_string_pretty(cache)?;

    let temporary_path = path.with_extension("json.tmp");

    fs::write(&temporary_path, contents)?;

    if path.exists() {
        fs::remove_file(&path)?;
    }

    fs::rename(temporary_path, path)?;

    Ok(())
}

// ============================================================
// HTTP CLIENT
// ============================================================

fn create_client() -> AppResult<Client> {
    let client = Client::builder()
        .user_agent("Cassini-Downloader/1.0")
        .timeout(Duration::from_secs(300))
        .build()?;

    Ok(client)
}

// ============================================================
// GITHUB RELEASE RETRIEVAL
// ============================================================

fn get_all_releases(
    repository: &str,
) -> AppResult<Vec<GithubRelease>> {
    let client = create_client()?;

    let mut releases = Vec::new();
    let mut page = 1;

    loop {
        let url = format!(
            "https://api.github.com/repos/{}/releases?per_page=100&page={}",
            repository,
            page
        );

        let response = client
            .get(&url)
            .send()?
            .error_for_status()?;

        let mut page_releases: Vec<GithubRelease> =
            response.json()?;

        let count = page_releases.len();

        releases.append(&mut page_releases);

        if count < 100 {
            break;
        }

        page += 1;
    }

    Ok(releases)
}

// ============================================================
// VERSION PARSING
// ============================================================

fn parse_version(
    tag: &str,
    prefix: &str,
) -> Option<Version> {
    let version_string = tag.strip_prefix(prefix)?;

    Version::parse(version_string).ok()
}

// ============================================================
// VERSION DISCOVERY
// ============================================================

fn get_available_versions(
    repository: &str,
    software: &Software,
) -> AppResult<Vec<AvailableVersion>> {
    println!(
        "\nChecking GitHub releases for {}...",
        software.name
    );

    let releases = get_all_releases(repository)?;

    // Architecture of the Cassini executable.
    let architecture = env::consts::ARCH;

    let asset_pattern = software
        .asset_patterns
        .get(architecture)
        .ok_or_else(|| {
            format!(
                "Unsupported architecture: {}",
                architecture
            )
        })?;

    let mut versions = Vec::new();

    for release in releases {
        // Ignore drafts and prereleases.
        if release.draft || release.prerelease {
            continue;
        }

        // Check whether this release belongs to this software.
        let Some(version) = parse_version(
            &release.tag_name,
            &software.tag_prefix,
        ) else {
            continue;
        };

        // Find the compatible ZIP file.
        let matching_assets: Vec<&GithubAsset> =
            release.assets.iter().filter(|asset| {
                asset.name.to_lowercase().ends_with(".zip")
                    && asset.name
                        .to_lowercase()
                        .contains(&asset_pattern.to_lowercase())
            }).collect();

        // Only accept releases with exactly one matching ZIP.
        if matching_assets.len() != 1 {
            continue;
        }

        let asset = matching_assets[0];

        versions.push(AvailableVersion {
            version,
            tag: release.tag_name,
            display_name: release.name.unwrap_or_default(),
            download_url: asset.browser_download_url.clone(),
        });
    }

    // Sort newest version first.
    versions.sort_by(|a, b| b.version.cmp(&a.version));

    if versions.is_empty() {
        return Err(format!(
            "No compatible stable releases found for {}",
            software.name
        ).into());
    }

    Ok(versions)
}

// ============================================================
// MANUAL VERSION CACHE REFRESH
// ============================================================

fn refresh_version_cache(
    config: &Config,
) -> AppResult<VersionCache> {
    println!("\nRefreshing GitHub versions...");

    let mut cache = VersionCache::new();

    for software in &config.software {
        println!("\nChecking {}...", software.name);

        let versions = get_available_versions(
            &config.repository,
            software,
        )?;

        println!(
            "Found {} versions.",
            versions.len()
        );

        cache.insert(
            software.id.clone(),
            versions,
        );
    }

    // Save only after all software has been retrieved.
    save_version_cache(&cache)?;

    println!("\nVersion cache updated successfully.");

    Ok(cache)
}

// ============================================================
// FIRST RUN CACHE INITIALISATION
// ============================================================

fn initialize_version_cache(
    config: &Config,
) -> AppResult<VersionCache> {
    let path = get_version_cache_path()?;

    if path.exists() {
        println!("Loading cached versions...");

        let cache = load_version_cache()?;

        // Ensure every configured product has cached data.
        for software in &config.software {
            if !cache.contains_key(&software.id) {
                return Err(format!(
                    "No cached versions for {}. \
                     Select Refresh GitHub versions.",
                    software.name
                ).into());
            }
        }

        return Ok(cache);
    }

    println!("First run detected.");
    println!("Retrieving versions from GitHub...");

    refresh_version_cache(config)
}

// ============================================================
// VERSION SELECTION
// ============================================================

fn select_version(
    versions: &[AvailableVersion],
    installed_version: Option<&str>,
) -> AppResult<AvailableVersion> {
    println!("\nAvailable versions:");

    let choices: Vec<String> = versions
        .iter()
        .enumerate()
        .map(|(index, version)| {
            let mut label = format!(
                "v{}",
                version.version
            );

            if index == 0 {
                label.push_str("  [Recommended - Latest]");
            }

            if installed_version == Some(
                version.version.to_string().as_str()
            ) {
                label.push_str("  [Installed]");
            }

            if !version.display_name.is_empty()
                && version.display_name != version.tag
            {
                label.push_str(&format!(
                    "  - {}",
                    version.display_name
                ));
            }

            label
        })
        .collect();

    let selected = Select::new()
        .with_prompt("Choose a version")
        .items(&choices)
        .default(0)
        .interact()?;

    Ok(versions[selected].clone())
}

// ============================================================
// DOWNLOAD
// ============================================================

fn download_release(
    url: &str,
) -> AppResult<Vec<u8>> {
    println!("\nDownloading release...");

    let client = create_client()?;

    let response = client
        .get(url)
        .send()?
        .error_for_status()?;

    let bytes = response.bytes()?;

    println!("Download complete.");

    Ok(bytes.to_vec())
}

// ============================================================
// ZIP EXTRACTION
// ============================================================

fn extract_zip(
    data: &[u8],
    destination: &Path,
) -> AppResult<()> {
    let cursor = Cursor::new(data);

    let mut archive = ZipArchive::new(cursor)?;

    fs::create_dir_all(destination)?;

    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;

        // Skip symbolic links.
        let unix_mode = entry.unix_mode().unwrap_or(0);

        if unix_mode & 0o170000 == 0o120000 {
            continue;
        }

        // Prevent ZIP path traversal.
        let Some(relative_path) = entry.enclosed_name() else {
            continue;
        };

        let output_path = destination.join(relative_path);

        if entry.is_dir() {
            fs::create_dir_all(&output_path)?;
        } else {
            if let Some(parent) = output_path.parent() {
                fs::create_dir_all(parent)?;
            }

            let mut output_file = File::create(&output_path)?;

            io::copy(
                &mut entry,
                &mut output_file,
            )?;
        }
    }

    Ok(())
}

// ============================================================
// POWERSHELL HELPERS
// ============================================================

fn powershell_quote(value: &str) -> String {
    format!(
        "'{}'",
        value.replace('\'', "''")
    )
}

fn run_powershell(
    script: &str,
) -> AppResult<()> {
    let status = Command::new("powershell")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            script,
        ])
        .status()?;

    if !status.success() {
        return Err(
            "PowerShell command failed".into()
        );
    }

    Ok(())
}

// ============================================================
// ADD TO WINDOWS PATH
// ============================================================

fn add_to_path(
    directory: &Path,
) -> AppResult<()> {
    let path = directory
        .to_string_lossy()
        .to_string();

    let quoted = powershell_quote(&path);

    let script = format!(
        "$new = {}; \
         $current = [Environment]::GetEnvironmentVariable('Path', 'User'); \
         $entries = @($current -split ';' | Where-Object {{ $_ -ne '' }}); \
         if (-not ($entries | Where-Object {{ \
             $_.TrimEnd('\\') -ieq $new.TrimEnd('\\') \
         }})) {{ \
             $updated = @($entries + $new) -join ';'; \
             [Environment]::SetEnvironmentVariable('Path', $updated, 'User'); \
         }}",
        quoted
    );

    run_powershell(&script)?;

    println!(
        "Added to PATH: {}",
        path
    );

    Ok(())
}

// ============================================================
// REMOVE FROM WINDOWS PATH
// ============================================================

fn remove_from_path(
    directory: &Path,
) -> AppResult<()> {
    let path = directory
        .to_string_lossy()
        .to_string();

    let quoted = powershell_quote(&path);

    let script = format!(
        "$target = {}; \
         $current = [Environment]::GetEnvironmentVariable('Path', 'User'); \
         $entries = @($current -split ';' | Where-Object {{ \
             $_ -ne '' -and \
             $_.TrimEnd('\\') -ine $target.TrimEnd('\\') \
         }}); \
         [Environment]::SetEnvironmentVariable('Path', ($entries -join ';'), 'User');",
        quoted
    );

    run_powershell(&script)?;

    println!(
        "Removed from PATH: {}",
        path
    );

    Ok(())
}

// ============================================================
// INSTALL SOFTWARE
// ============================================================

fn install_software(
    software: &Software,
    database: &mut InstallationDatabase,
    cache: &VersionCache,
) -> AppResult<()> {
    // Get versions from local cache.
    let versions = cache
        .get(&software.id)
        .ok_or_else(|| {
            format!(
                "No cached versions available for {}",
                software.name
            )
        })?;

    let installed_version = database
        .installations
        .iter()
        .find(|item| item.id == software.id)
        .map(|item| item.version.as_str());

    // Let the user choose a version.
    let selected = select_version(
        versions,
        installed_version,
    )?;

    println!(
        "\nInstalling {} v{}...",
        software.name,
        selected.version
    );

    // Download selected version.
    let archive_data = download_release(
        &selected.download_url
    )?;

    let install_path = get_install_directory(
        &software.id
    )?;

    let parent = install_path
        .parent()
        .ok_or("Invalid installation path")?;

    fs::create_dir_all(parent)?;

    let staging_path = parent.join(
        format!("{}.staging", software.id)
    );

    let backup_path = parent.join(
        format!("{}.backup", software.id)
    );

    if staging_path.exists() {
        fs::remove_dir_all(&staging_path)?;
    }

    if backup_path.exists() {
        fs::remove_dir_all(&backup_path)?;
    }

    // Extract into staging directory.
    println!("Extracting files...");

    extract_zip(
        &archive_data,
        &staging_path,
    )?;

    let staging_bin_path = staging_path.join(
        &software.bin_path
    );

    if !staging_bin_path.exists() {
        fs::remove_dir_all(&staging_path)?;

        return Err(format!(
            "Binary directory not found: {}",
            software.bin_path
        ).into());
    }

    let old_installation_exists = install_path.exists();

    // Move existing installation to backup.
    if old_installation_exists {
        fs::rename(
            &install_path,
            &backup_path,
        )?;
    }

    // Move new installation into place.
    if let Err(error) = fs::rename(
        &staging_path,
        &install_path,
    ) {
        if old_installation_exists {
            let _ = fs::rename(
                &backup_path,
                &install_path,
            );
        }

        return Err(error.into());
    }

    let final_bin_path = install_path.join(
        &software.bin_path
    );

    // Add new binary directory to PATH.
    if let Err(error) = add_to_path(&final_bin_path) {
        let _ = fs::remove_dir_all(&install_path);

        if old_installation_exists {
            let _ = fs::rename(
                &backup_path,
                &install_path,
            );
        }

        return Err(error);
    }

    // Remove old installation backup.
    if backup_path.exists() {
        fs::remove_dir_all(&backup_path)?;
    }

    // Update database.
    database.installations.retain(
        |item| item.id != software.id
    );

    database.installations.push(
        InstalledSoftware {
            id: software.id.clone(),
            version: selected.version.to_string(),
            install_path: install_path
                .to_string_lossy()
                .to_string(),
            bin_path: final_bin_path
                .to_string_lossy()
                .to_string(),
        }
    );

    save_database(database)?;

    println!(
        "\nSuccessfully installed {} v{}!",
        software.name,
        selected.version
    );

    println!(
        "Installation directory: {}",
        install_path.display()
    );

    println!(
        "\nRestart your terminal to use the updated PATH."
    );

    Ok(())
}

// ============================================================
// UNINSTALL SOFTWARE
// ============================================================

fn uninstall_software(
    software: &Software,
    database: &mut InstallationDatabase,
) -> AppResult<()> {
    let Some(installed) = database
        .installations
        .iter()
        .find(|item| item.id == software.id)
        .cloned()
    else {
        println!(
            "{} is not installed.",
            software.name
        );

        return Ok(());
    };

    let confirmed = Confirm::new()
        .with_prompt(format!(
            "Uninstall {}?",
            software.name
        ))
        .default(false)
        .interact()?;

    if !confirmed {
        return Ok(());
    }

    let bin_path = PathBuf::from(
        &installed.bin_path
    );

    let install_path = PathBuf::from(
        &installed.install_path
    );

    // Check whether another product uses the same PATH.
    let shared_path = database
        .installations
        .iter()
        .any(|item| {
            item.id != software.id
                && item.bin_path.eq_ignore_ascii_case(
                    &installed.bin_path
                )
        });

    if !shared_path {
        remove_from_path(&bin_path)?;
    }

    if install_path.exists() {
        fs::remove_dir_all(&install_path)?;
    }

    database.installations.retain(
        |item| item.id != software.id
    );

    save_database(database)?;

    println!(
        "{} has been uninstalled.",
        software.name
    );

    Ok(())
}

// ============================================================
// SOFTWARE MENU
// ============================================================

fn software_menu(
    software: &Software,
    database: &mut InstallationDatabase,
    cache: &VersionCache,
) -> AppResult<()> {
    loop {
        let installed = database
            .installations
            .iter()
            .find(|item| item.id == software.id);

        let status = match installed {
            Some(item) => format!(
                "Installed: v{}",
                item.version
            ),
            None => "Not installed".to_string(),
        };

        println!(
            "\n{} - {}",
            software.name,
            software.description
        );

        println!("{}", status);

        let options = [
            "Install / Change version",
            "Uninstall",
            "Back",
        ];

        let selection = Select::new()
            .with_prompt("Choose an action")
            .items(&options)
            .default(0)
            .interact()?;

        match selection {
            0 => {
                if let Err(error) = install_software(
                    software,
                    database,
                    cache,
                ) {
                    eprintln!(
                        "\nInstallation failed: {}",
                        error
                    );
                }
            }

            1 => {
                if let Err(error) = uninstall_software(
                    software,
                    database,
                ) {
                    eprintln!(
                        "\nUninstallation failed: {}",
                        error
                    );
                }
            }

            2 => break,

            _ => unreachable!(),
        }
    }

    Ok(())
}

// ============================================================
// MAIN MENU
// ============================================================

fn run() -> AppResult<()> {
    let config = load_config()?;

    if !config.repository.contains('/')
        || config.repository.split('/').count() != 2
    {
        return Err(
            "Repository must use OWNER/REPOSITORY format".into()
        );
    }

    let mut database = load_database()?;

    // GitHub is only accessed automatically on first run.
    let mut cache = initialize_version_cache(&config)?;

    println!("\n=================================");
    println!("             CASSINI");
    println!("        Titan / Titanium");
    println!("=================================");

    loop {
        let mut options: Vec<String> = config
            .software
            .iter()
            .map(|software| {
                let installed = database
                    .installations
                    .iter()
                    .find(|item| item.id == software.id);

                match installed {
                    Some(item) => format!(
                        "{} - Installed v{}",
                        software.name,
                        item.version
                    ),

                    None => format!(
                        "{} - Not installed",
                        software.name
                    ),
                }
            })
            .collect();

        options.push(
            "Refresh GitHub versions".to_string()
        );

        options.push(
            "Exit".to_string()
        );

        let selection = Select::new()
            .with_prompt("Select an option")
            .items(&options)
            .default(0)
            .interact()?;

        if selection < config.software.len() {
            let software = &config.software[selection];

            if let Err(error) = software_menu(
                software,
                &mut database,
                &cache,
            ) {
                eprintln!(
                    "\nError: {}",
                    error
                );
            }
        } else if selection == config.software.len() {
            // Manually refresh GitHub release information.
            match refresh_version_cache(&config) {
                Ok(updated_cache) => {
                    cache = updated_cache;

                    println!(
                        "\nThe local version list has been updated."
                    );
                }

                Err(error) => {
                    eprintln!(
                        "\nCould not refresh versions: {}",
                        error
                    );

                    println!(
                        "Your previous cache has been retained."
                    );
                }
            }
        } else {
            break;
        }
    }

    println!(
        "\nThank you for using Cassini."
    );

    Ok(())
}

// ============================================================
// ENTRY POINT
// ============================================================

fn main() {
    if let Err(error) = run() {
        eprintln!(
            "\nCassini error: {}",
            error
        );
    }

    println!("\nPress Enter to close...");

    let mut input = String::new();

    let _ = io::stdin().read_line(&mut input);
}

/*
It takes a version tag of "titan-v{1.0.0}" and name "titan-{windows-x64}.zip" for example
(the braces means it can be replaced for a different version or OS)

Cassini reads .zip files for easy downloading

Due to the using the Github API for reading versions, there is a limit to the amount of requests(60/h i think).

Please test because i can't run rust
*/
