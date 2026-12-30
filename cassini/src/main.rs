use anyhow::{bail, Context, Result};
use dialoguer::{Confirm, Input, Select};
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
#[cfg(windows)]
use winreg::{enums::*, RegKey};
use zip::ZipArchive;

const PRODUCTS: &[(&str, &str)] = &[("titan", "Titan"), ("titanium", "Titanium")];

type RepositoryStore = HashMap<String, String>;
type VersionCache = HashMap<String, Vec<AvailableVersion>>;

struct Software {
    id: &'static str,
    name: &'static str,
    repository: String,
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

// -----------------------------------------------------------------------------
// LOCAL FILES
// -----------------------------------------------------------------------------

fn data_dir() -> Result<PathBuf> {
    #[cfg(windows)]
    let base = PathBuf::from(env::var("LOCALAPPDATA").context("LOCALAPPDATA not found")?);

    #[cfg(target_os = "macos")]
    let base = PathBuf::from(env::var("HOME").context("HOME not found")?)
        .join("Library")
        .join("Application Support");

    #[cfg(all(unix, not(target_os = "macos")))]
    let base = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local").join("share")))
        .context("Neither XDG_DATA_HOME nor HOME is set")?;

    let path = base.join("Cassini");
    fs::create_dir_all(&path)?;
    Ok(path)
}

fn install_path(id: &str) -> Result<PathBuf> {
    #[cfg(windows)]
    let path = PathBuf::from(env::var("LOCALAPPDATA").context("LOCALAPPDATA not found")?)
        .join("Programs")
        .join("Cassini")
        .join(id);

    #[cfg(unix)]
    let path = data_dir()?.join("Programs").join(id);

    Ok(path)
}

fn json_path(name: &str) -> Result<PathBuf> {
    Ok(data_dir()?.join(name))
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let contents = fs::read_to_string(path)
        .with_context(|| format!("Could not read {}", path.display()))?;
    Ok(serde_json::from_str(&contents)?)
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let temporary = path.with_extension("tmp");
    let backup = path.with_extension("bak");
    fs::write(&temporary, serde_json::to_vec_pretty(value)?)?;

    let had_original = path.exists();
    if had_original {
        if backup.exists() {
            fs::remove_file(&backup)?;
        }
        fs::rename(path, &backup)?;
    }

    if let Err(error) = fs::rename(&temporary, path) {
        if had_original {
            let _ = fs::rename(&backup, path);
        }
        return Err(error.into());
    }

    if backup.exists() {
        let _ = fs::remove_file(backup);
    }
    Ok(())
}

fn load_repositories() -> Result<RepositoryStore> {
    let path = json_path("repositories.json")?;
    if !path.exists() {
        return Ok(HashMap::new());
    }

    // Also accepts the repository-object format used by the previous build.
    let value: serde_json::Value = read_json(&path)?;
    let mut repositories = HashMap::new();
    if let Some(entries) = value.as_object() {
        for (id, entry) in entries {
            let name = entry
                .as_str()
                .or_else(|| entry.get("full_name").and_then(serde_json::Value::as_str));
            if let Some(name) = name {
                repositories.insert(id.clone(), normalise_repository(name)?);
            }
        }
    }
    Ok(repositories)
}

fn save_repositories(repositories: &RepositoryStore) -> Result<()> {
    write_json(&json_path("repositories.json")?, repositories)
}

fn load_database() -> Result<InstallationDatabase> {
    let path = json_path("installations.json")?;
    if path.exists() {
        read_json(&path)
    } else {
        Ok(InstallationDatabase::default())
    }
}

fn save_database(database: &InstallationDatabase) -> Result<()> {
    write_json(&json_path("installations.json")?, database)
}

fn load_cache() -> Result<VersionCache> {
    read_json(&json_path("versions.json")?)
}

fn save_cache(cache: &VersionCache) -> Result<()> {
    write_json(&json_path("versions.json")?, cache)
}

// -----------------------------------------------------------------------------
// REPOSITORY SETUP
// -----------------------------------------------------------------------------

fn normalise_repository(value: &str) -> Result<String> {
    let value = value.trim().trim_end_matches('/');
    let value = value
        .strip_prefix("https://github.com/")
        .or_else(|| value.strip_prefix("http://github.com/"))
        .unwrap_or(value);
    let value = value.strip_suffix(".git").unwrap_or(value);
    let mut parts = value.split('/');
    let owner = parts.next().unwrap_or_default();
    let repository = parts.next().unwrap_or_default();
    if owner.is_empty()
        || repository.is_empty()
        || parts.next().is_some()
        || value.chars().any(char::is_whitespace)
    {
        bail!("Enter a GitHub repository as OWNER/REPOSITORY or a GitHub URL");
    }

    Ok(value.to_string())
}

fn prompt_repository(name: &str) -> Result<String> {
    let input = Input::<String>::new()
        .with_prompt(format!("GitHub repository for {} (OWNER/REPOSITORY)", name))
        .interact_text()?;
    normalise_repository(&input)
}

fn configure_repositories(repositories: &mut RepositoryStore) -> Result<()> {
    for &(id, name) in PRODUCTS {
        if !repositories.contains_key(id) {
            println!("\nCassini needs the GitHub repository for {}.", name);
            let repository = prompt_repository(name)?;
            repositories.insert(id.to_string(), repository);
            save_repositories(repositories)?;
        }
    }
    Ok(())
}

fn change_repository(repositories: &mut RepositoryStore) -> Result<()> {
    let choices: Vec<String> = PRODUCTS
        .iter()
        .map(|(id, name)| {
            format!(
                "{} ({})",
                name,
                repositories.get(*id).map(String::as_str).unwrap_or("Not set")
            )
        })
        .collect();
    let selected = Select::new()
        .with_prompt("Which product's repository should be changed?")
        .items(&choices)
        .default(0)
        .interact()?;

    let (id, name) = PRODUCTS[selected];
    let repository = prompt_repository(name)?;
    repositories.insert(id.to_string(), repository);
    save_repositories(repositories)
}

fn build_software(repositories: &RepositoryStore) -> Result<Vec<Software>> {
    PRODUCTS
        .iter()
        .map(|&(id, name)| {
            Ok(Software {
                id,
                name,
                repository: repositories
                    .get(id)
                    .with_context(|| format!("No repository configured for {}", name))?
                    .clone(),
            })
        })
        .collect()
}

// -----------------------------------------------------------------------------
// GITHUB RELEASES
// -----------------------------------------------------------------------------

fn create_client() -> Result<Client> {
    Ok(Client::builder()
        .user_agent("Cassini-Downloader/1.0")
        .timeout(Duration::from_secs(300))
        .build()?)
}

fn get_releases(client: &Client, repository: &str) -> Result<Vec<GithubRelease>> {
    let mut releases = Vec::new();
    for page in 1.. {
        let mut batch: Vec<GithubRelease> = client
            .get(format!(
                "https://api.github.com/repos/{}/releases?per_page=100&page={}",
                repository, page
            ))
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

fn parse_version(tag: &str) -> Option<Version> {
    for (index, character) in tag.char_indices() {
        if character.is_ascii_digit()
            || (character == 'v'
                && tag.as_bytes().get(index + 1).is_some_and(u8::is_ascii_digit))
        {
            let start = if character == 'v' { index + 1 } else { index };
            if let Ok(version) = Version::parse(&tag[start..]) {
                if version.pre.is_empty() {
                    return Some(version);
                }
            }
        }
    }
    None
}

fn is_product_tag(tag: &str, id: &str) -> bool {
    tag.get(..id.len()).is_some_and(|prefix| prefix.eq_ignore_ascii_case(id))
        && tag
            .get(id.len()..)
            .and_then(|rest| rest.chars().next())
            .is_some_and(|character| !character.is_ascii_alphanumeric())
}

fn contains(value: &str, part: &str) -> bool {
    value
        .as_bytes()
        .windows(part.len())
        .any(|window| window.eq_ignore_ascii_case(part.as_bytes()))
}

fn choose_asset(assets: &[GithubAsset], architecture: &str, operating_system: &str) -> Option<&GithubAsset> {
    let architecture_markers: &[&str] = match architecture {
        "x86_64" => &["x86_64", "x86-64", "amd64", "x64"],
        "aarch64" => &["aarch64", "arm64", "arm-64"],
        _ => return None,
    };
    let platform_markers: &[&str] = match operating_system {
        "windows" => &["windows", "win32", "win64", "win-"],
        "linux" => &["linux"],
        "macos" => &["macos", "darwin", "osx", "mac-"],
        _ => return None,
    };
    let other_platform_markers: &[&str] = match operating_system {
        "windows" => &["linux", "darwin", "macos", "osx"],
        "linux" => &["windows", "win32", "win64", "darwin", "macos", "osx"],
        "macos" => &["windows", "win32", "win64", "linux"],
        _ => &[],
    };

    let candidates: Vec<&GithubAsset> = assets
        .iter()
        .filter(|asset| {
            asset.name.len() >= 4
                && asset.name.as_bytes()[asset.name.len() - 4..].eq_ignore_ascii_case(b".zip")
                && platform_markers.iter().any(|marker| contains(&asset.name, marker))
                && !other_platform_markers.iter().any(|marker| contains(&asset.name, marker))
                && architecture_markers.iter().any(|marker| contains(&asset.name, marker))
        })
        .collect();
    (candidates.len() == 1).then(|| candidates[0])
}

fn cache_key(software: &Software) -> String {
    format!("{}@{}", software.id, software.repository.to_ascii_lowercase())
}

fn discover_versions(
    client: &Client,
    software: &Software,
    shared_repository: bool,
) -> Result<Vec<AvailableVersion>> {
    println!("Checking {} releases ({})...", software.name, software.repository);
    let architecture = env::consts::ARCH;
    let operating_system = env::consts::OS;
    if !matches!(architecture, "x86_64" | "aarch64") {
        bail!("Unsupported CPU architecture: {}", architecture);
    }
    if !matches!(operating_system, "windows" | "linux" | "macos") {
        bail!("Unsupported operating system: {}", operating_system);
    }

    let mut versions = Vec::new();
    for release in get_releases(client, &software.repository)? {
        if release.draft || release.prerelease {
            continue;
        }
        if shared_repository && !is_product_tag(&release.tag_name, software.id) {
            continue;
        }
        let Some(version) = parse_version(&release.tag_name) else {
            continue;
        };
        let Some(asset) = choose_asset(&release.assets, architecture, operating_system) else {
            continue;
        };

        let display_name = release
            .name
            .filter(|name| !name.trim().is_empty() && name != &release.tag_name);
        versions.push(AvailableVersion {
            version,
            display_name,
            download_url: asset.browser_download_url.clone(),
        });
    }

    versions.sort_by(|a, b| b.version.cmp(&a.version));
    if versions.is_empty() {
        bail!(
            "No compatible stable ZIP releases found for {} on {} ({}). Check that the release provides a matching ZIP asset.",
            software.name,
            operating_system,
            architecture
        );
    }
    Ok(versions)
}

fn refresh_cache(software_list: &[Software], client: &Client) -> Result<VersionCache> {
    println!("\nRefreshing GitHub versions...");
    let mut cache = VersionCache::new();
    for software in software_list {
        let shared = software_list.iter().any(|other| {
            other.id != software.id
                && other.repository.eq_ignore_ascii_case(&software.repository)
        });
        let versions = discover_versions(client, software, shared)?;
        println!("Found {} versions for {}.", versions.len(), software.name);
        cache.insert(cache_key(software), versions);
    }
    save_cache(&cache)?;
    println!("Version cache updated.");
    Ok(cache)
}

fn initialize_cache(software_list: &[Software], client: &Client) -> Result<VersionCache> {
    let path = json_path("versions.json")?;
    if path.exists() {
        let cache = load_cache()?;
        if software_list.iter().all(|item| cache.contains_key(&cache_key(item))) {
            println!("Loaded cached versions.");
            return Ok(cache);
        }
        println!("Repository selections changed; updating the version cache.");
    } else {
        println!("First run; retrieving GitHub releases.");
    }
    refresh_cache(software_list, client)
}

// -----------------------------------------------------------------------------
// VERSION SELECTION AND DOWNLOAD
// -----------------------------------------------------------------------------

fn select_version(versions: &[AvailableVersion], installed: Option<&Version>) -> Result<usize> {
    let choices: Vec<String> = versions
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let mut label = format!("v{}", item.version);
            if index == 0 {
                label.push_str(" [Recommended - Latest]");
            }
            if installed == Some(&item.version) {
                label.push_str(" [Installed]");
            }
            if let Some(name) = item.display_name.as_deref() {
                if !name.is_empty() {
                    label.push_str(" - ");
                    label.push_str(name);
                }
            }
            label
        })
        .collect();
    Ok(Select::new()
        .with_prompt("Choose a version")
        .items(&choices)
        .default(0)
        .interact()?)
}

fn download(client: &Client, url: &str) -> Result<Vec<u8>> {
    println!("\nDownloading release...");
    let bytes = client.get(url).send()?.error_for_status()?.bytes()?;
    println!("Download complete.");
    Ok(bytes.to_vec())
}

// -----------------------------------------------------------------------------
// ZIP HANDLING
// -----------------------------------------------------------------------------

fn find_binary_directory(data: &[u8], product_name: &str) -> Result<PathBuf> {
    let mut archive = ZipArchive::new(Cursor::new(data))?;
    let mut executables: Vec<(PathBuf, PathBuf, bool)> = Vec::new();

    for index in 0..archive.len() {
        let entry = archive.by_index(index)?;
        let Some(path) = entry.enclosed_name() else { continue };
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let stem_bytes = stem.as_bytes();
        let product_bytes = product_name.as_bytes();
        let matches_name = stem.eq_ignore_ascii_case(product_name)
            || (stem_bytes.len() > product_bytes.len()
                && stem_bytes[..product_bytes.len()].eq_ignore_ascii_case(product_bytes)
                && matches!(stem_bytes[product_bytes.len()], b'-' | b'_'));

        #[cfg(windows)]
        let is_executable = path
            .extension()
            .map(|extension| extension.to_string_lossy().eq_ignore_ascii_case("exe"))
            .unwrap_or(false);
        #[cfg(unix)]
        let is_executable = entry.unix_mode().is_some_and(|mode| mode & 0o111 != 0) || matches_name;
        if entry.is_dir() || !is_executable {
            continue;
        }
        executables.push((
            path.to_path_buf(),
            path.parent().unwrap_or(Path::new("")).to_path_buf(),
            matches_name,
        ));
    }

    if executables.is_empty() {
        bail!("The ZIP contains no executable files that Cassini can identify for this platform.");
    }

    let mut directories: Vec<PathBuf> = executables
        .iter()
        .filter(|(_, _, named)| *named)
        .map(|(_, directory, _)| directory.clone())
        .collect();
    directories.sort();
    directories.dedup();
    if directories.len() == 1 {
        return Ok(directories.remove(0));
    }

    let mut directories: Vec<PathBuf> = executables
        .iter()
        .map(|(_, directory, _)| directory.clone())
        .collect();
    directories.sort();
    directories.dedup();
    if directories.len() == 1 {
        return Ok(directories.remove(0));
    }

    let choices: Vec<String> = directories.iter().map(|path| path.display().to_string()).collect();
    let selected = Select::new()
        .with_prompt("Choose the directory containing the main executable")
        .items(&choices)
        .default(0)
        .interact()?;
    Ok(directories.swap_remove(selected))
}

fn extract_zip(data: &[u8], destination: &Path) -> Result<()> {
    let mut archive = ZipArchive::new(Cursor::new(data))?;
    fs::create_dir_all(destination)?;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        if entry.unix_mode().unwrap_or(0) & 0o170000 == 0o120000 {
            continue;
        }
        let Some(relative) = entry.enclosed_name() else { continue };
        let output = destination.join(relative);
        if entry.is_dir() {
            fs::create_dir_all(output)?;
        } else {
            if let Some(parent) = output.parent() {
                fs::create_dir_all(parent)?;
            }
            #[cfg(unix)]
            let unix_mode = entry.unix_mode();
            io::copy(&mut entry, &mut File::create(&output)?)?;
            #[cfg(unix)]
            if let Some(mode) = unix_mode {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&output, fs::Permissions::from_mode(mode & 0o777))?;
            }
        }
    }
    Ok(())
}

// -----------------------------------------------------------------------------
// CROSS-PLATFORM USER PATH
// -----------------------------------------------------------------------------

#[cfg(windows)]
fn modify_user_path(directory: &Path, add: bool) -> Result<bool> {
    let environment = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey("Environment")?
        .0;
    let target = directory.to_string_lossy().into_owned();
    let current: String = environment.get_value("Path").unwrap_or_default();
    let normalise = |value: &str| value.trim().trim_end_matches(|c| c == '\\' || c == '/').to_ascii_lowercase();
    let target_key = normalise(&target);
    let mut entries: Vec<String> = current
        .split(';')
        .filter(|entry| !entry.trim().is_empty())
        .map(str::to_string)
        .collect();
    let exists = entries.iter().any(|entry| normalise(entry) == target_key);

    if add && !exists {
        entries.push(target.clone());
    } else if !add && exists {
        entries.retain(|entry| normalise(entry) != target_key);
    } else {
        return Ok(false);
    }
    environment.set_value("Path", &entries.join(";"))?;
    println!("{} PATH: {}", if add { "Added to" } else { "Removed from" }, target);
    Ok(true)
}

#[cfg(unix)]
fn modify_user_path(directory: &Path, add: bool) -> Result<bool> {
    let home = PathBuf::from(env::var("HOME").context("HOME not found")?);
    let shell = env::var("SHELL").unwrap_or_default();
    let shell_name = Path::new(&shell)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("sh");

    let config = match shell_name {
        "fish" => {
            let directory = home.join(".config").join("fish").join("conf.d");
            fs::create_dir_all(&directory)?;
            directory.join("cassini.fish")
        }
        "zsh" => home.join(".zshrc"),
        "bash" => home.join(".bashrc"),
        _ => home.join(".profile"),
    };

    let target = directory.to_string_lossy().into_owned();
    // Each Cassini-managed entry is tagged so uninstalling one product cannot
    // remove PATH entries belonging to another product.
    let marker = format!("# cassini-path:{}", target);
    let existing = fs::read_to_string(&config).unwrap_or_default();
    let lines: Vec<&str> = existing.lines().collect();
    let present = lines.iter().any(|line| line.trim_end() == marker);

    if add {
        if present {
            return Ok(false);
        }
        let escaped = target
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('$', "\\$")
            .replace('`', "\\`");
        let command = if shell_name == "fish" {
            // Fish supports quoted paths and fish_add_path is idempotent.
            let fish_path = target.replace('\\', "\\\\").replace('\'', "\\'");
            format!("fish_add_path -- '{}'", fish_path)
        } else {
            format!("export PATH=\"$PATH:{}\"", escaped)
        };
        let mut output = existing;
        if !output.is_empty() && !output.ends_with('\n') {
            output.push('\n');
        }
        output.push_str(&marker);
        output.push('\n');
        output.push_str(&command);
        output.push('\n');
        if let Some(parent) = config.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&config, output)?;
    } else {
        if !present {
            return Ok(false);
        }
        let mut output = String::new();
        let mut skip_command = false;
        for line in lines {
            if line.trim_end() == marker {
                skip_command = true;
                continue;
            }
            if skip_command {
                skip_command = false;
                continue;
            }
            output.push_str(line);
            output.push('\n');
        }
        fs::write(&config, output)?;
    }

    println!("{} PATH in {}: {}", if add { "Added to" } else { "Removed from" }, config.display(), target);
    println!("Restart your terminal (or source the shell configuration) to apply the change.");
    Ok(true)
}

#[cfg(not(any(windows, unix)))]
fn modify_user_path(_directory: &Path, _add: bool) -> Result<bool> {
    bail!("Automatic PATH management is not supported on this operating system.");
}

// -----------------------------------------------------------------------------
// INSTALL / UNINSTALL
// -----------------------------------------------------------------------------

fn install_software(
    software: &Software,
    database: &mut InstallationDatabase,
    cache: &VersionCache,
    client: &Client,
) -> Result<()> {
    let versions = cache
        .get(&cache_key(software))
        .with_context(|| format!("No cached releases for {}. Refresh versions first.", software.name))?;
    let installed = database.installations
        .iter()
        .find(|item| item.id == software.id)
        .map(|item| &item.version);
    let selected = &versions[select_version(versions, installed)?];

    println!("\nInstalling {} v{}...", software.name, selected.version);
    let archive = download(client, &selected.download_url)?;
    let binary_relative = find_binary_directory(&archive, software.name)?;
    let destination = install_path(software.id)?;
    let parent = destination.parent().context("Invalid installation directory")?;
    fs::create_dir_all(parent)?;
    let staging = parent.join(format!("{}.staging", software.id));
    let backup = parent.join(format!("{}.backup", software.id));
    if staging.exists() { fs::remove_dir_all(&staging)?; }
    if backup.exists() { fs::remove_dir_all(&backup)?; }

    println!("Extracting files...");
    extract_zip(&archive, &staging)?;
    if !staging.join(&binary_relative).is_dir() {
        fs::remove_dir_all(&staging)?;
        bail!("The detected executable directory was not extracted correctly.");
    }

    let had_installation = destination.exists();
    if had_installation {
        fs::rename(&destination, &backup)?;
    }
    if let Err(error) = fs::rename(&staging, &destination) {
        if had_installation { let _ = fs::rename(&backup, &destination); }
        return Err(error.into());
    }

    let final_bin = destination.join(&binary_relative);
    let path_added = match modify_user_path(&final_bin, true) {
        Ok(changed) => changed,
        Err(error) => {
            let _ = fs::remove_dir_all(&destination);
            if had_installation { let _ = fs::rename(&backup, &destination); }
            return Err(error);
        }
    };

    let old_database = database.clone();
    database.installations.retain(|item| item.id != software.id);
    database.installations.push(InstalledSoftware {
        id: software.id.to_string(),
        version: selected.version.clone(),
        install_path: destination.to_string_lossy().into_owned(),
        bin_path: final_bin.to_string_lossy().into_owned(),
    });

    if let Err(error) = save_database(database) {
        *database = old_database;
        if path_added { let _ = modify_user_path(&final_bin, false); }
        let _ = fs::remove_dir_all(&destination);
        if had_installation { let _ = fs::rename(&backup, &destination); }
        return Err(error);
    }
    if backup.exists() { let _ = fs::remove_dir_all(backup); }

    println!("\nSuccessfully installed {} v{}!", software.name, selected.version);
    println!("Installation directory: {}", destination.display());
    println!("Restart your terminal to use the updated PATH.");
    Ok(())
}

fn uninstall_software(software: &Software, database: &mut InstallationDatabase) -> Result<()> {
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
        item.id != software.id && item.bin_path.eq_ignore_ascii_case(&installed.bin_path)
    });
    if !shared_path {
        modify_user_path(Path::new(&installed.bin_path), false)?;
    }
    let directory = PathBuf::from(&installed.install_path);
    if directory.exists() { fs::remove_dir_all(directory)?; }

    let old_database = database.clone();
    database.installations.retain(|item| item.id != software.id);
    if let Err(error) = save_database(database) {
        *database = old_database;
        return Err(error);
    }
    println!("{} has been uninstalled.", software.name);
    Ok(())
}

// -----------------------------------------------------------------------------
// MENUS
// -----------------------------------------------------------------------------

fn software_menu(
    software: &Software,
    database: &mut InstallationDatabase,
    cache: &VersionCache,
    client: &Client,
) -> Result<()> {
    loop {
        let installed = database.installations.iter().find(|item| item.id == software.id);
        println!("\n{} ({})", software.name, software.repository);
        println!(
            "{}",
            installed
                .map(|item| format!("Installed: v{}", item.version))
                .unwrap_or_else(|| "Not installed".to_string())
        );
        match Select::new()
            .with_prompt("Choose an action")
            .items(["Install / Change version", "Uninstall", "Back"])
            .default(0)
            .interact()?
        {
            0 => if let Err(error) = install_software(software, database, cache, client) {
                eprintln!("\nInstallation failed: {:#}", error);
            },
            1 => if let Err(error) = uninstall_software(software, database) {
                eprintln!("\nUninstallation failed: {:#}", error);
            },
            _ => break,
        }
    }
    Ok(())
}

fn run() -> Result<()> {
    let client = create_client()?;
    let mut repositories = load_repositories()?;
    configure_repositories(&mut repositories)?;
    let mut software_list = build_software(&repositories)?;
    let mut database = load_database()?;
    let mut cache = initialize_cache(&software_list, &client)?;

    println!("\n=================================\n             CASSINI\n        Titan / Titanium\n=================================");
    loop {
        let mut options: Vec<String> = software_list
            .iter()
            .map(|software| {
                match database.installations.iter().find(|item| item.id == software.id) {
                    Some(item) => format!("{} - Installed v{}", software.name, item.version),
                    None => format!("{} - Not installed", software.name),
                }
            })
            .collect();
        options.extend(["Change GitHub repository".to_string(), "Refresh GitHub versions".to_string(), "Exit".to_string()]);

        let selection = Select::new()
            .with_prompt("Select an option")
            .items(&options)
            .default(0)
            .interact()?;

        if selection < software_list.len() {
            if let Err(error) = software_menu(
                &software_list[selection], &mut database, &cache, &client,
            ) {
                eprintln!("\nError: {:#}", error);
            }
        } else if selection == software_list.len() {
            match change_repository(&mut repositories) {
                Ok(()) => {
                    software_list = build_software(&repositories)?;
                    match refresh_cache(&software_list, &client) {
                        Ok(updated) => {
                            cache = updated;
                            println!("Repository and version cache updated.");
                        }
                        Err(error) => eprintln!("Could not retrieve new releases: {:#}", error),
                    }
                }
                Err(error) => eprintln!("Could not change repository: {:#}", error),
            }
        } else if selection == software_list.len() + 1 {
            match refresh_cache(&software_list, &client) {
                Ok(updated) => {
                    cache = updated;
                    println!("Version cache updated.");
                }
                Err(error) => eprintln!("Could not refresh versions: {:#}", error),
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
