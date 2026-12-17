//Info at EOF
use anyhow::{bail, Context, Result};
use dialoguer::{Confirm, Select};
use reqwest::blocking::Client;
use semver::Version;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    collections::HashMap,
    env,
    fs::{self, File},
    io::{self, Cursor},
    path::{Path, PathBuf},
    time::Duration,
};
use winreg::{enums::*, RegKey};
use zip::ZipArchive;

// ============================================================
// DATA STRUCTURES
// ============================================================

#[derive(Deserialize)]
struct Config {
    repository: String,
    software: Vec<Software>,
}

#[derive(Clone, Deserialize)]
struct Software {
    id: String,
    name: String,
    description: String,
    tag_prefix: String,
    asset_patterns: HashMap<String, String>,
    bin_path: String,
}

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    name: Option<String>,
    draft: bool,
    prerelease: bool,
    assets: Vec<GithubAsset>,
}

#[derive(Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Serialize, Deserialize)]
struct AvailableVersion {
    version: Version,
    display_name: Option<String>,
    download_url: String,
}

type VersionCache = HashMap<String, Vec<AvailableVersion>>;

#[derive(Clone, Default, Serialize, Deserialize)]
struct InstallationDatabase {
    installations: Vec<InstalledSoftware>,
}

#[derive(Clone, Serialize, Deserialize)]
struct InstalledSoftware {
    id: String,
    version: Version,
    install_path: String,
    bin_path: String,
}

// ============================================================
// PATHS AND JSON STORAGE
// ============================================================

fn data_dir() -> Result<PathBuf> {
    let path = PathBuf::from(
        env::var("LOCALAPPDATA").context("LOCALAPPDATA not found")?
    )
    .join("Cassini");

    fs::create_dir_all(&path)?;
    Ok(path)
}

fn config_path() -> Result<PathBuf> {
    let executable = env::current_exe()?;
    let path = executable
        .parent()
        .context("Executable directory not found")?
        .join("cassini.json");

    if path.exists() {
        return Ok(path);
    }

    let path = env::current_dir()?.join("cassini.json");

    if path.exists() {
        return Ok(path);
    }

    bail!("Could not find cassini.json")
}

fn install_path(id: &str) -> Result<PathBuf> {
    Ok(PathBuf::from(env::var("LOCALAPPDATA")?)
        .join("Programs")
        .join("Cassini")
        .join(id))
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let contents = fs::read_to_string(path)
        .with_context(|| format!("Could not read {}", path.display()))?;

    Ok(serde_json::from_str(&contents)?)
}

// Write JSON using a temporary file and backup.
// The original is restored if replacement fails.
fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let contents = serde_json::to_vec_pretty(value)?;
    let temporary = path.with_extension("tmp");
    let backup = path.with_extension("bak");

    fs::write(&temporary, contents)?;

    if backup.exists() {
        fs::remove_file(&backup)?;
    }

    let had_original = path.exists();

    if had_original {
        fs::rename(path, &backup)?;
    }

    if let Err(error) = fs::rename(&temporary, path) {
        if had_original {
            let _ = fs::rename(&backup, path);
        }

        return Err(error.into());
    }

    if backup.exists() {
        fs::remove_file(backup)?;
    }

    Ok(())
}

fn load_config() -> Result<Config> {
    let config: Config = read_json(&config_path()?)?;

    if config.repository.split('/').count() != 2
        || config.repository.contains(' ')
    {
        bail!("Repository must use OWNER/REPOSITORY format");
    }

    Ok(config)
}

fn database_path() -> Result<PathBuf> {
    Ok(data_dir()?.join("installations.json"))
}

fn cache_path() -> Result<PathBuf> {
    Ok(data_dir()?.join("versions.json"))
}

fn load_database() -> Result<InstallationDatabase> {
    let path = database_path()?;

    if !path.exists() {
        return Ok(InstallationDatabase::default());
    }

    read_json(&path)
}

fn save_database(database: &InstallationDatabase) -> Result<()> {
    write_json(&database_path()?, database)
}

fn load_cache() -> Result<VersionCache> {
    read_json(&cache_path()?)
}

fn save_cache(cache: &VersionCache) -> Result<()> {
    write_json(&cache_path()?, cache)
}

// ============================================================
// HTTP AND GITHUB
// ============================================================

fn create_client() -> Result<Client> {
    Ok(Client::builder()
        .user_agent("Cassini-Downloader/1.0")
        .timeout(Duration::from_secs(300))
        .build()?)
}

fn get_releases(client: &Client, repository: &str) -> Result<Vec<GithubRelease>> {
    let mut releases = Vec::new();

    for page in 1.. {
        let url = format!(
            "https://api.github.com/repos/{}/releases?per_page=100&page={}",
            repository, page
        );

        let mut batch: Vec<GithubRelease> = client
            .get(url)
            .send()?
            .error_for_status()?
            .json()?;

        let count = batch.len();
        releases.append(&mut batch);

        if count < 100 {
            break;
        }
    }

    Ok(releases)
}

fn discover_versions(
    client: &Client,
    repository: &str,
    software: &Software,
) -> Result<Vec<AvailableVersion>> {
    println!("Checking GitHub releases for {}...", software.name);

    let architecture = env::consts::ARCH;

    let pattern = software
        .asset_patterns
        .get(architecture)
        .with_context(|| format!("Unsupported architecture: {}", architecture))?;

    let mut versions = Vec::new();

    for release in get_releases(client, repository)? {
        if release.draft || release.prerelease {
            continue;
        }

        let Some(version_text) = release.tag_name.strip_prefix(&software.tag_prefix)
        else {
            continue;
        };

        let Ok(version) = Version::parse(version_text) else {
            continue;
        };

        // Compare ASCII asset names without allocating a lowercase copy.
        let pattern_bytes = pattern.as_bytes();
        let mut matching = release.assets.iter().filter(|asset| {
            let name = asset.name.as_bytes();

            !pattern_bytes.is_empty()
                && name.len() >= 4
                && name[name.len() - 4..].eq_ignore_ascii_case(b".zip")
                && name
                    .windows(pattern_bytes.len())
                    .any(|part| part.eq_ignore_ascii_case(pattern_bytes))
        });

        let Some(asset) = matching.next() else {
            continue;
        };

        // Reject ambiguous releases with multiple matching archives.
        if matching.next().is_some() {
            continue;
        }

        let display_name = release
            .name
            .filter(|name| !name.is_empty() && name != &release.tag_name);

        versions.push(AvailableVersion {
            version,
            display_name,
            download_url: asset.browser_download_url.clone(),
        });
    }

    versions.sort_by(|a, b| b.version.cmp(&a.version));

    if versions.is_empty() {
        bail!("No compatible stable releases found for {}", software.name);
    }

    Ok(versions)
}

fn refresh_cache(config: &Config, client: &Client) -> Result<VersionCache> {
    println!("\nRefreshing GitHub versions...");

    let mut cache = VersionCache::new();

    for software in &config.software {
        println!("\nChecking {}...", software.name);

        let versions = discover_versions(
            client,
            &config.repository,
            software,
        )?;

        println!("Found {} versions.", versions.len());
        cache.insert(software.id.clone(), versions);
    }

    // Only replace the cache after every product has been retrieved.
    save_cache(&cache)?;

    println!("\nVersion cache updated.");
    Ok(cache)
}

fn initialize_cache(config: &Config, client: &Client) -> Result<VersionCache> {
    let path = cache_path()?;

    if path.exists() {
        println!("Loading cached versions...");

        let cache: VersionCache = load_cache()?;

        for software in &config.software {
            if !cache.contains_key(&software.id) {
                bail!(
                    "No cached versions for {}. Use manual refresh.",
                    software.name
                );
            }
        }

        return Ok(cache);
    }

    println!("First run detected. Retrieving versions...");
    refresh_cache(config, client)
}

// ============================================================
// VERSION SELECTION AND DOWNLOADING
// ============================================================

fn select_version(
    versions: &[AvailableVersion],
    installed: Option<&Version>,
) -> Result<usize> {
    let choices: Vec<String> = versions
        .iter()
        .enumerate()
        .map(|(index, version)| {
            let mut label = format!("v{}", version.version);

            if index == 0 {
                label.push_str(" [Recommended - Latest]");
            }

            if installed == Some(&version.version) {
                label.push_str(" [Installed]");
            }

            if let Some(name) = version.display_name.as_deref() {
                if !name.is_empty() {
                    label.push_str(" - ");
                    label.push_str(name);
                }
            }

            label
        })
        .collect();

    let selected = Select::new()
        .with_prompt("Choose a version")
        .items(&choices)
        .default(0)
        .interact()?;

    Ok(selected)
}

fn download(client: &Client, url: &str) -> Result<Vec<u8>> {
    println!("\nDownloading release...");

    let bytes = client
        .get(url)
        .send()?
        .error_for_status()?
        .bytes()?;

    println!("Download complete.");
    Ok(bytes.to_vec())
}

// ============================================================
// SAFE ZIP EXTRACTION
// ============================================================

fn extract_zip(data: &[u8], destination: &Path) -> Result<()> {
    let mut archive = ZipArchive::new(Cursor::new(data))?;

    fs::create_dir_all(destination)?;

    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;

        // Skip symbolic links.
        if entry.unix_mode().unwrap_or(0) & 0o170000 == 0o120000 {
            continue;
        }

        // Reject paths that escape the destination.
        let Some(relative) = entry.enclosed_name() else {
            continue;
        };

        let output = destination.join(relative);

        if entry.is_dir() {
            fs::create_dir_all(output)?;
            continue;
        }

        if let Some(parent) = output.parent() {
            fs::create_dir_all(parent)?;
        }

        let mut file = File::create(output)?;
        io::copy(&mut entry, &mut file)?;
    }

    Ok(())
}

// ============================================================
// WINDOWS USER PATH MANAGEMENT
// ============================================================

fn modify_user_path(directory: &Path, add: bool) -> Result<bool> {
    let environment = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey("Environment")?
        .0;

    let target = directory.to_string_lossy().to_string();

    let current: String = environment
        .get_value("Path")
        .unwrap_or_default();

    let mut entries: Vec<String> = current
        .split(';')
        .filter(|entry| !entry.trim().is_empty())
        .map(str::to_string)
        .collect();

    let normalise = |value: &str| {
        value.trim().trim_end_matches('\\').to_lowercase()
    };

    let exists = entries
        .iter()
        .any(|entry| normalise(entry) == normalise(&target));

    if add && !exists {
        entries.push(target.clone());
    } else if !add && exists {
        entries.retain(|entry| normalise(entry) != normalise(&target));
    } else {
        return Ok(false);
    }

    environment.set_value("Path", &entries.join(";"))?;

    println!(
        "{} PATH: {}",
        if add { "Added to" } else { "Removed from" },
        target
    );

    Ok(true)
}

// ============================================================
// INSTALLATION
// ============================================================

fn install_software(
    software: &Software,
    database: &mut InstallationDatabase,
    cache: &VersionCache,
    client: &Client,
) -> Result<()> {
    let versions = cache
        .get(&software.id)
        .with_context(|| format!("No cached versions for {}", software.name))?;

    let installed = database.installations
        .iter()
        .find(|item| item.id == software.id)
        .map(|item| &item.version);

    let selected_index = select_version(versions, installed)?;
    let selected = &versions[selected_index];

    println!(
        "\nInstalling {} v{}...",
        software.name, selected.version
    );

    let archive = download(client, &selected.download_url)?;
    let destination = install_path(&software.id)?;

    let parent = destination.parent()
        .context("Invalid installation directory")?;

    fs::create_dir_all(parent)?;

    let staging = parent.join(format!("{}.staging", software.id));
    let backup = parent.join(format!("{}.backup", software.id));

    if staging.exists() {
        fs::remove_dir_all(&staging)?;
    }

    if backup.exists() {
        fs::remove_dir_all(&backup)?;
    }

    println!("Extracting files...");
    extract_zip(&archive, &staging)?;

    let staging_bin = staging.join(&software.bin_path);

    if !staging_bin.is_dir() {
        fs::remove_dir_all(&staging)?;
        bail!("Binary directory not found: {}", software.bin_path);
    }

    let had_old_installation = destination.exists();

    if had_old_installation {
        fs::rename(&destination, &backup)?;
    }

    if let Err(error) = fs::rename(&staging, &destination) {
        if had_old_installation {
            let _ = fs::rename(&backup, &destination);
        }
        return Err(error.into());
    }

    let final_bin = destination.join(&software.bin_path);

    // Add PATH before committing the database.
    let path_was_added = match modify_user_path(&final_bin, true) {
        Ok(changed) => changed,
        Err(error) => {
            let _ = fs::remove_dir_all(&destination);

            if had_old_installation {
                let _ = fs::rename(&backup, &destination);
            }

            return Err(error);
        }
    };

    let old_database = database.clone();

    database.installations.retain(|item| item.id != software.id);

    database.installations.push(InstalledSoftware {
        id: software.id.clone(),
        version: selected.version.clone(),
        install_path: destination.to_string_lossy().into_owned(),
        bin_path: final_bin.to_string_lossy().into_owned(),
    });

    if let Err(error) = save_database(database) {
        *database = old_database;

        if path_was_added {
            let _ = modify_user_path(&final_bin, false);
        }

        let _ = fs::remove_dir_all(&destination);

        if had_old_installation {
            let _ = fs::rename(&backup, &destination);
        }

        return Err(error);
    }

    // Installation and database update have succeeded.
    if backup.exists() {
        fs::remove_dir_all(backup)?;
    }

    println!(
        "\nSuccessfully installed {} v{}!",
        software.name, selected.version
    );

    println!("Installation directory: {}", destination.display());
    println!("Restart your terminal to use the updated PATH.");

    Ok(())
}

// ============================================================
// UNINSTALLATION
// ============================================================

fn uninstall_software(
    software: &Software,
    database: &mut InstallationDatabase,
) -> Result<()> {
    let Some(installed) = database.installations
        .iter()
        .find(|item| item.id == software.id)
        .cloned()
    else {
        println!("{} is not installed.", software.name);
        return Ok(());
    };

    if !Confirm::new()
        .with_prompt(format!("Uninstall {}?", software.name))
        .default(false)
        .interact()?
    {
        return Ok(());
    }

    let shared_path = database.installations.iter().any(|item| {
        item.id != software.id
            && item.bin_path.eq_ignore_ascii_case(&installed.bin_path)
    });

    if !shared_path {
        modify_user_path(Path::new(&installed.bin_path), false)?;
    }

    let directory = PathBuf::from(&installed.install_path);

    if directory.exists() {
        fs::remove_dir_all(&directory)?;
    }

    let old_database = database.clone();

    database.installations.retain(|item| item.id != software.id);

    if let Err(error) = save_database(database) {
        *database = old_database;
        return Err(error);
    }

    println!("{} has been uninstalled.", software.name);
    Ok(())
}

// ============================================================
// MENUS
// ============================================================

fn software_menu(
    software: &Software,
    database: &mut InstallationDatabase,
    cache: &VersionCache,
    client: &Client,
) -> Result<()> {
    loop {
        let installed = database.installations
            .iter()
            .find(|item| item.id == software.id);

        println!(
            "\n{} - {}",
            software.name, software.description
        );

        println!(
            "{}",
            installed
                .map(|item| format!("Installed: v{}", item.version))
                .unwrap_or_else(|| "Not installed".into())
        );

        let options = [
            "Install / Change version",
            "Uninstall",
            "Back",
        ];

        match Select::new()
            .with_prompt("Choose an action")
            .items(options)
            .default(0)
            .interact()?
        {
            0 => {
                if let Err(error) = install_software(
                    software, database, cache, client
                ) {
                    eprintln!("\nInstallation failed: {:#}", error);
                }
            }
            1 => {
                if let Err(error) = uninstall_software(software, database) {
                    eprintln!("\nUninstallation failed: {:#}", error);
                }
            }
            _ => break,
        }
    }

    Ok(())
}

fn run() -> Result<()> {
    let config = load_config()?;
    let mut database = load_database()?;

    // One HTTP client is reused throughout the program.
    let client = create_client()?;

    // GitHub is accessed automatically only on the first run.
    let mut cache = initialize_cache(&config, &client)?;

    println!("\n=================================");
    println!("             CASSINI");
    println!("        Titan / Titanium");
    println!("=================================");

    loop {
        let mut options: Vec<String> = config.software.iter().map(|software| {
            match database.installations.iter()
                .find(|item| item.id == software.id)
            {
                Some(item) => format!(
                    "{} - Installed v{}",
                    software.name, item.version
                ),
                None => format!("{} - Not installed", software.name),
            }
        }).collect();

        options.extend([
            "Refresh GitHub versions".into(),
            "Exit".into(),
        ]);

        let selection = Select::new()
            .with_prompt("Select an option")
            .items(&options)
            .default(0)
            .interact()?;

        if selection < config.software.len() {
            if let Err(error) = software_menu(
                &config.software[selection],
                &mut database,
                &cache,
                &client,
            ) {
                eprintln!("\nError: {:#}", error);
            }
        } else if selection == config.software.len() {
            match refresh_cache(&config, &client) {
                Ok(updated) => {
                    cache = updated;
                    println!("The local version list has been updated.");
                }
                Err(error) => {
                    eprintln!("Could not refresh versions: {:#}", error);
                    println!("Your previous cache has been retained.");
                }
            }
        } else {
            break;
        }
    }

    println!("\nThank you for using Cassini.");
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("\nCassini encountered an error:\n{:#}", error);
        std::process::exit(1);
    }
}

/*
It takes a version tag of "titan-v{1.0.0}" and name "titan-{windows-x64}.zip" for example
(the braces means it can be replaced for a different version or OS)

Cassini reads .zip files for easy downloading

Due to the using the Github API for reading versions, there is a limit to the amount of requests(60/h i think).

Please test because i can't run rust
*/
