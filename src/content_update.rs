//! Client content manifest and HTTP files, prepared once per server startup.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::Value;
use sha1::{Digest, Sha1};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

mod loading_tip;
mod social_integrations;

/// Optional client content updates based on an externally supplied APK asset tree.
#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ContentUpdateOptions {
    /// Directory containing the original fingerprint.json and game files.
    pub assets_dir: PathBuf,
    /// Suppress generated farm visitors while retaining tutorial visitors.
    pub disable_visitors: bool,
    /// Add the server version to the loading tip pool at every level (default: true).
    pub show_server_version_tip: bool,
    /// Remove the stock community buttons from the About screen.
    pub remove_default_community_links: bool,
    /// Disable third-party features, advertising and tracking controlled by client assets.
    pub disable_social_integrations: bool,
    /// Built-in compatibility patches for managed client assets.
    pub recommended_patches: RecommendedPatches,
    /// Manifest-relative file name to local replacement file.
    pub files: BTreeMap<String, PathBuf>,
}

impl Default for ContentUpdateOptions {
    fn default() -> Self {
        Self {
            assets_dir: PathBuf::new(),
            disable_visitors: false,
            show_server_version_tip: true,
            remove_default_community_links: false,
            disable_social_integrations: false,
            recommended_patches: RecommendedPatches::default(),
            files: BTreeMap::new(),
        }
    }
}

/// Recommended client compatibility patches. Each patch can be turned off individually.
#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RecommendedPatches {
    /// Apply the enabled patches in this section (default: true).
    pub enabled: bool,
    /// Set Enabled=false in the client Supercell ID config (default: true).
    pub disable_supercell_id: bool,
}

impl Default for RecommendedPatches {
    fn default() -> Self {
        Self { enabled: true, disable_supercell_id: true }
    }
}

pub(crate) struct ContentUpdate {
    pub master: String,
    pub manifest: String,
    pub disable_visitors: bool,
    root: PathBuf,
    hashes: BTreeMap<String, String>,
    replacements: BTreeMap<String, Vec<u8>>,
}

const PEOPLE: &str = "data/people_spawners.csv";
const SUPERCELL_ID: &str = "supercell_id_config.json";
const ABOUT_LAYOUT: &str = "data/about_layout.csv";

fn sha(bytes: &[u8]) -> String {
    crate::net::connection::hex(&Sha1::digest(bytes))
}

fn safe_name(name: &str) -> bool {
    name.split('/').all(|part| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    })
}

fn original(root: &Path, name: &str, hash: &str) -> Result<Vec<u8>> {
    let path = root.join(name).canonicalize()?;
    ensure!(path.starts_with(root), "asset escapes assets_dir: {name}");
    let bytes = std::fs::read(path)?;
    ensure!(sha(&bytes) == hash, "original asset hash mismatch: {name}");
    Ok(bytes)
}

impl ContentUpdate {
    pub fn load(options: &ContentUpdateOptions) -> Result<Self> {
        let root = options.assets_dir.canonicalize().context("opening updates.assets_dir")?;
        let mut manifest: Value = serde_json::from_slice(&std::fs::read(root.join("fingerprint.json"))?)?;
        ensure!(manifest["version"] == "1.43.150", "expected a 1.43.150 content manifest");
        let original_master = manifest["sha"]
            .as_str()
            .context("missing manifest master hash")?
            .to_owned();
        let mut original_digest = Sha1::new();
        let files = manifest["files"].as_array_mut().context("missing manifest files")?;
        let mut hashes = BTreeMap::new();
        let mut replacements = BTreeMap::new();
        let mut master = Sha1::new();
        let patch_supercell_id = options.disable_social_integrations
            || (options.recommended_patches.enabled && options.recommended_patches.disable_supercell_id);
        let remove_community_links = options.disable_social_integrations
            || options.remove_default_community_links;
        for entry in files {
            let name = entry["file"].as_str().context("missing asset name")?.to_owned();
            let original_hash = entry["sha"].as_str().context("missing asset hash")?.to_owned();
            ensure!(safe_name(&name), "invalid asset name: {name}");
            ensure!(
                original_hash.len() == 40
                    && original_hash.bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
                "invalid SHA-1 for {name}"
            );
            original_digest.update(original_hash.as_bytes());
            let mut replacement = options.files.get(&name)
                .map(|path| {
                    std::fs::read(path)
                        .with_context(|| format!("reading replacement {}", path.display()))
                })
                .transpose()?;
            let patch: Option<fn(&[u8]) -> Result<Vec<u8>>> = match name.as_str() {
                PEOPLE if options.disable_visitors => Some(disable_visitors),
                loading_tip::LEVELS if options.show_server_version_tip => Some(loading_tip::add_to_levels),
                loading_tip::TEXTS if options.show_server_version_tip => Some(loading_tip::add_text),
                SUPERCELL_ID if patch_supercell_id => Some(disable_supercell_id),
                social_integrations::FEATURES if options.disable_social_integrations => Some(social_integrations::disable_features),
                social_integrations::TRACKING if options.disable_social_integrations => Some(social_integrations::disable_tracking),
                social_integrations::SETTINGS if options.disable_social_integrations => Some(social_integrations::disable_personalised_offers),
                _ => None,
            };
            if let Some(patch) = patch {
                let bytes = match replacement {
                    Some(bytes) => bytes,
                    None => original(&root, &name, &original_hash)?,
                };
                replacement = Some(patch(&bytes).with_context(|| format!("patching {name}"))?);
            }
            if options.disable_social_integrations && name == loading_tip::LEVELS {
                let bytes = match replacement {
                    Some(bytes) => bytes,
                    None => original(&root, &name, &original_hash)?,
                };
                replacement = Some(social_integrations::remove_hints(&bytes)
                    .with_context(|| format!("patching {name}"))?);
            }
            if remove_community_links && name == ABOUT_LAYOUT {
                let stock = original(&root, &name, &original_hash)?;
                let base = replacement.as_deref().unwrap_or(&stock);
                replacement = Some(remove_default_community_links(&stock, base)
                    .with_context(|| format!("patching {name}"))?);
            }
            if let Some(bytes) = replacement {
                entry["sha"] = Value::String(sha(&bytes));
                // Explicit replacements must be delivered during the login update.
                entry.as_object_mut().unwrap().remove("defer");
                replacements.insert(name.clone(), bytes);
            }
            let hash = entry["sha"].as_str().unwrap();
            master.update(hash.as_bytes());
            ensure!(hashes.insert(name.clone(), hash.to_owned()).is_none(), "duplicate asset: {name}");
        }
        ensure!(
            crate::net::connection::hex(&original_digest.finalize()) == original_master,
            "original manifest master hash mismatch"
        );
        for name in options.files.keys() {
            ensure!(hashes.contains_key(name), "replacement is absent from original manifest: {name}");
        }
        ensure!(!options.disable_visitors || replacements.contains_key(PEOPLE), "manifest lacks {PEOPLE}");
        ensure!(!patch_supercell_id || replacements.contains_key(SUPERCELL_ID), "manifest lacks {SUPERCELL_ID}");
        ensure!(
            !remove_community_links || replacements.contains_key(ABOUT_LAYOUT),
            "manifest lacks {ABOUT_LAYOUT}"
        );
        if options.show_server_version_tip {
            for name in [loading_tip::LEVELS, loading_tip::TEXTS] {
                ensure!(replacements.contains_key(name), "manifest lacks {name}");
            }
        }
        if options.disable_social_integrations {
            for name in [
                social_integrations::FEATURES,
                social_integrations::TRACKING,
                social_integrations::SETTINGS,
                loading_tip::LEVELS,
            ] {
                ensure!(replacements.contains_key(name), "manifest lacks {name}");
            }
        }
        let master = crate::net::connection::hex(&master.finalize());
        manifest["sha"] = Value::String(master.clone());
        let manifest = serde_json::to_string(&manifest)?;
        ensure!(manifest.len() <= 900_000, "content manifest exceeds client string limit");
        Ok(Self {
            master,
            manifest,
            disable_visitors: options.disable_visitors,
            root,
            hashes,
            replacements,
        })
    }

    pub fn file(&self, path: &str) -> Result<Option<Vec<u8>>> {
        let Some(name) = path.strip_prefix("/content/")
            .and_then(|path| path.strip_prefix(&self.master))
            .and_then(|path| path.strip_prefix('/'))
        else {
            return Ok(None);
        };
        let Some(hash) = self.hashes.get(name) else {
            return Ok(None);
        };
        if let Some(bytes) = self.replacements.get(name) {
            return Ok(Some(bytes.clone()));
        }
        // Original files allow switching back to the stock content manifest.
        Ok(Some(original(&self.root, name, hash)?))
    }
}

fn remove_default_community_links(stock: &[u8], base: &[u8]) -> Result<Vec<u8>> {
    let mut stock = csv::Reader::from_reader(stock);
    let stock_tid = stock.headers()?.iter().position(|name| name == "CommunityButtonTID")
        .context("missing stock CommunityButtonTID column")?;
    let mut stock_ids = BTreeSet::new();
    for row in stock.records().skip(1) {
        let row = row?;
        if !row[stock_tid].is_empty() {
            stock_ids.insert(row[stock_tid].to_owned());
        }
    }

    let mut input = csv::Reader::from_reader(base);
    let headers = input.headers()?.clone();
    let tid = headers.iter().position(|name| name == "CommunityButtonTID")
        .context("missing CommunityButtonTID column")?;
    let community_columns: Vec<_> = headers.iter().enumerate()
        .filter_map(|(index, name)| name.starts_with("CommunityButton").then_some(index))
        .collect();
    let mut output = csv::WriterBuilder::new().terminator(csv::Terminator::CRLF).from_writer(Vec::new());
    output.write_record(&headers)?;
    let mut rows = input.records();
    output.write_record(&rows.next().context("missing About layout column types")??)?;
    for row in rows {
        let row = row?;
        if stock_ids.contains(&row[tid]) {
            let remaining: csv::StringRecord = row.iter().enumerate()
                .map(|(index, value)| if community_columns.contains(&index) { "" } else { value })
                .collect();
            if remaining.iter().any(|value| !value.is_empty()) {
                output.write_record(&remaining)?;
            }
        } else {
            output.write_record(&row)?;
        }
    }
    Ok(output.into_inner()?)
}

fn disable_supercell_id(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut config: Value = serde_json::from_slice(bytes)?;
    let enabled = config.get_mut("Enabled").context("missing Enabled field")?;
    if enabled.as_bool().context("Enabled must be a boolean")? {
        *enabled = Value::Bool(false);
        Ok(serde_json::to_vec(&config)?)
    } else {
        Ok(bytes.to_vec())
    }
}

/// The shipped spawner CSV has a header, type row and one numeric data row.
/// Preserve its other columns and line endings, including custom overrides.
fn disable_visitors(bytes: &[u8]) -> Result<Vec<u8>> {
    let text = std::str::from_utf8(bytes)?;
    let mut lines = text.split_inclusive('\n');
    let header = lines.next().context("missing people spawner header")?;
    let types = lines.next().context("missing people spawner types")?;
    let columns: Vec<_> = header.trim_end().split(',').map(|s| s.trim_matches('"')).collect();
    let unlock = columns.iter().position(|&s| s == "UnlockLevel").context("missing UnlockLevel")?;
    let forced = columns.iter().position(|&s| s == "ForcedUnlockLevel").context("missing ForcedUnlockLevel")?;
    let mut output = format!("{header}{types}");
    let mut found = false;
    for line in lines {
        let row = line.trim_end_matches(['\r', '\n']);
        let mut values: Vec<_> = row.split(',').collect();
        if values[0].trim_matches('"') == "PeopleSpawner" {
            ensure!(values.len() == columns.len(), "invalid PeopleSpawner row");
            values[unlock] = "9999";
            values[forced] = "9999";
            found = true;
        }
        output.push_str(&values.join(","));
        output.push_str(&line[row.len()..]);
    }
    ensure!(found, "missing PeopleSpawner row");
    Ok(output.into_bytes())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    pub(crate) fn fixture(label: &str) -> ContentUpdateOptions {
        let root = std::env::temp_dir().join(format!("hd-content-{}-{label}", std::process::id()));
        std::fs::create_dir_all(root.join("data")).unwrap();
        let people = b"Name,UnlockLevel,ForcedUnlockLevel,MaxPeople\r\nString,int,int,int\r\nPeopleSpawner,6,9,2\r\n";
        let other = b"stock";
        std::fs::write(root.join(PEOPLE), people).unwrap();
        std::fs::write(root.join("data/other.csv"), other).unwrap();
        std::fs::write(root.join("custom.csv"), "replacement").unwrap();
        let hashes = [sha(people), sha(other)];
        let fingerprint = json!({
            "version": "1.43.150",
            "sha": sha(hashes.concat().as_bytes()),
            "files": [
                {"file": PEOPLE, "sha": hashes[0]},
                {"file": "data/other.csv", "sha": hashes[1]},
            ],
        });
        std::fs::write(root.join("fingerprint.json"), fingerprint.to_string()).unwrap();
        ContentUpdateOptions {
            assets_dir: root.clone(),
            disable_visitors: true,
            show_server_version_tip: false,
            remove_default_community_links: false,
            disable_social_integrations: false,
            recommended_patches: RecommendedPatches { enabled: false, ..Default::default() },
            files: BTreeMap::from([("data/other.csv".to_owned(), root.join("custom.csv"))]),
        }
    }

    #[test]
    fn updates_hash_exact_bytes_and_restore_originals() {
        let mut options = fixture("manifest");
        let update = ContentUpdate::load(&options).unwrap();
        let manifest: Value = serde_json::from_str(&update.manifest).unwrap();
        let path = format!("/content/{}/", update.master);
        let people = update.file(&format!("{path}{PEOPLE}")).unwrap().unwrap();
        assert_eq!(people, b"Name,UnlockLevel,ForcedUnlockLevel,MaxPeople\r\nString,int,int,int\r\nPeopleSpawner,9999,9999,2\r\n");
        assert_eq!(manifest["files"][0]["sha"], sha(&people));
        let other = update.file(&format!("{path}data/other.csv")).unwrap().unwrap();
        assert_eq!(other, b"replacement");
        assert_eq!(manifest["files"][1]["sha"], sha(&other));
        assert_eq!(update.master, sha(format!("{}{}", sha(&people), sha(&other)).as_bytes()));
        assert!(update.file(&format!("{path}../custom.csv")).unwrap().is_none());
        assert!(update.file("/content/wrong/data/other.csv").unwrap().is_none());

        options.disable_visitors = false;
        options.files.clear();
        let stock = ContentUpdate::load(&options).unwrap();
        assert_ne!(stock.master, update.master);
        assert_eq!(stock.file(&format!("/content/{}/data/other.csv", stock.master)).unwrap().unwrap(), b"stock");
        std::fs::remove_dir_all(options.assets_dir).unwrap();
    }

    #[test]
    fn version_tip_is_added_to_each_level_in_custom_assets() {
        let mut options = fixture("version-tip");
        let root = &options.assets_dir;
        let levels = "Level,Reward,LoadingHintTIDs\r\nint,String,String\r\n1,\"a,b\",First\r\n,,Second\r\n2,,Third";
        let texts = "Name,EN,Comments\r\nString,String,String\r\nTID_HINT_HD_SERVER_VERSION,Old version,\"keep\r\nthis\"\r\nFirst,First hint,";
        let mut manifest: Value = serde_json::from_slice(&std::fs::read(root.join("fingerprint.json")).unwrap()).unwrap();
        let files = manifest["files"].as_array_mut().unwrap();
        for (name, bytes) in [(loading_tip::LEVELS, levels), (loading_tip::TEXTS, texts)] {
            let path = root.join(name.rsplit_once('/').unwrap().1);
            std::fs::write(&path, bytes).unwrap();
            options.files.insert(name.to_owned(), path);
            files.push(json!({"file": name, "sha": sha(b"stock"), "defer": true}));
        }
        manifest["sha"] = json!(sha(files.iter().map(|file| file["sha"].as_str().unwrap()).collect::<String>().as_bytes()));
        std::fs::write(root.join("fingerprint.json"), manifest.to_string()).unwrap();

        options.show_server_version_tip = true;
        let update = ContentUpdate::load(&options).unwrap();
        let served_levels = update.file(&format!("/content/{}/{}", update.master, loading_tip::LEVELS)).unwrap().unwrap();
        let served_texts = update.file(&format!("/content/{}/{}", update.master, loading_tip::TEXTS)).unwrap().unwrap();
        assert_eq!(served_levels, b"Level,Reward,LoadingHintTIDs\r\nint,String,String\r\n1,\"a,b\",First\r\n,,Second\r\n,,TID_HINT_HD_SERVER_VERSION\r\n2,,Third\r\n,,TID_HINT_HD_SERVER_VERSION\r\n");
        assert_eq!(served_texts, concat!(
            "Name,EN,Comments\r\nString,String,String\r\nTID_HINT_HD_SERVER_VERSION,Running on hd-server ",
            env!("CARGO_PKG_VERSION"), "!,\"keep\r\nthis\"\r\nFirst,First hint,"
        ).as_bytes());
        assert_eq!(loading_tip::add_to_levels(&served_levels).unwrap(), served_levels);
        assert_eq!(loading_tip::add_text(&served_texts).unwrap(), served_texts);
        std::fs::remove_dir_all(root).unwrap();
    }
}
