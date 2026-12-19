//! Client content manifest and HTTP files, prepared once per server startup.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::Value;
use sha1::{Digest, Sha1};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

/// Optional client content updates based on an externally supplied APK asset tree.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ContentUpdateOptions {
    /// Directory containing the original fingerprint.json and game files.
    pub assets_dir: PathBuf,
    /// Suppress generated farm visitors while retaining tutorial visitors.
    pub disable_visitors: bool,
    /// Manifest-relative file name to local replacement file.
    pub files: BTreeMap<String, PathBuf>,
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
            if options.disable_visitors && name == PEOPLE {
                let bytes = match replacement {
                    Some(bytes) => bytes,
                    None => original(&root, &name, &original_hash)?,
                };
                replacement = Some(disable_visitors(&bytes)?);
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
}
