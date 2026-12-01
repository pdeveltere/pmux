//! The sidebar's folder tree, persisted as TOML in `~/.config/pmux/workspaces.toml`: nested
//! `[[folder]]` tables. Configs from before folders nested (`[[workspace]]` with a flat `projects`
//! list) are read once and written back as folders.
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// The whole config file.
#[derive(Serialize, Deserialize, Default)]
pub struct Config {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folder: Vec<FolderCfg>,
    /// The old format: read, never written.
    #[serde(default, skip_serializing)]
    pub workspace: Vec<WsCfg>,
}

impl Config {
    /// Still in the old `[[workspace]]` format.
    pub fn is_legacy(&self) -> bool {
        self.folder.is_empty() && !self.workspace.is_empty()
    }

    /// The top-level folders, converting an old config's workspaces (each with its projects as
    /// children).
    pub fn into_folders(self) -> Vec<FolderCfg> {
        if !self.is_legacy() {
            return self.folder;
        }
        self.workspace
            .into_iter()
            .map(|w| FolderCfg {
                path: tilde(&w.folder()),
                children: w.projects.into_iter().map(|p| FolderCfg { path: p, children: vec![] }).collect(),
            })
            .collect()
    }
}

/// A folder (`~`-relative where possible) and the folders listed under it.
#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct FolderCfg {
    pub path: String,
    #[serde(default, rename = "folder", skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<FolderCfg>,
}

/// An old-format workspace: its folder and its project directories (`~`-relative where possible). Its name is
/// the folder's (a `name` key from older configs is ignored).
#[derive(Serialize, Deserialize)]
pub struct WsCfg {
    /// Missing in configs from before workspaces had a folder: then it's the projects' common
    /// parent folder (`~` without projects).
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub projects: Vec<String>,
}

impl WsCfg {
    /// The workspace folder, absolute.
    pub fn folder(&self) -> PathBuf {
        if let Some(p) = &self.path {
            return expand(p);
        }
        let mut dirs = self.projects.iter().map(|p| expand(p));
        let Some(first) = dirs.next() else { return home() };
        let mut common = first.parent().map(Path::to_path_buf).unwrap_or(first);
        for d in dirs {
            while !d.starts_with(&common) {
                match common.parent() {
                    Some(p) => common = p.to_path_buf(),
                    None => break,
                }
            }
        }
        common
    }
}

/// `$HOME`, or `/` when unset.
pub fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/".into()))
}

/// Where pmux keeps state that isn't config: `$XDG_STATE_HOME/pmux`, else `~/.local/state/pmux`
/// (the same place the background pmux saves its terminals).
pub fn state_dir() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME").map_or_else(|| home().join(".local/state"), PathBuf::from).join("pmux")
}

fn path() -> PathBuf {
    home().join(".config/pmux/workspaces.toml")
}

/// The saved config: `Ok(None)` when there is no file yet, `Err` when it can't be read or parsed
/// (the caller must not overwrite it then: that would drop the user's workspaces).
pub fn load() -> Result<Option<Config>, String> {
    let p = path();
    let s = match fs::read_to_string(&p) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", p.display())),
    };
    toml::from_str(&s).map(Some).map_err(|e| format!("{}: {e}", p.display()))
}

/// Copy the config file to `workspaces.toml.<suffix>` unless that copy exists already.
pub fn backup(suffix: &str) {
    let p = path();
    let to = p.with_extension(format!("toml.{suffix}"));
    if !to.exists() {
        let _ = fs::copy(&p, &to);
    }
}

/// Write the config atomically (temp file + rename), so a crash never leaves it half written.
pub fn save(c: &Config) {
    let p = path();
    let _ = fs::create_dir_all(p.parent().unwrap());
    if let Ok(s) = toml::to_string_pretty(c) {
        let tmp = p.with_extension("toml.tmp");
        if fs::write(&tmp, s).is_ok() {
            let _ = fs::rename(&tmp, &p);
        }
    }
}

/// `~` / `~/x` → absolute path under `$HOME`.
pub fn expand(s: &str) -> PathBuf {
    if s == "~" {
        home()
    } else if let Some(r) = s.strip_prefix("~/") {
        home().join(r)
    } else {
        PathBuf::from(s)
    }
}

/// Inverse of `expand`: an absolute path under `$HOME` as `~/x`.
pub fn tilde(p: &Path) -> String {
    match p.strip_prefix(home()) {
        Ok(r) => format!("~/{}", r.display()),
        Err(_) => p.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_defaults_to_common_parent() {
        let ws = |projects: &[&str]| WsCfg {
            path: None,
            projects: projects.iter().map(std::string::ToString::to_string).collect(),
        };
        assert_eq!(ws(&["/a/b/x", "/a/b/y"]).folder(), PathBuf::from("/a/b"));
        assert_eq!(ws(&["/a/b/x", "/a/c"]).folder(), PathBuf::from("/a"));
        assert_eq!(ws(&["/a/b/x"]).folder(), PathBuf::from("/a/b"));
        assert_eq!(ws(&[]).folder(), home());
        let set = WsCfg { path: Some("/z".into()), ..ws(&["/a/b"]) };
        assert_eq!(set.folder(), PathBuf::from("/z"));
    }

    #[test]
    fn legacy_workspaces_become_folders() {
        let old: Config = toml::from_str(
            "[[workspace]]\npath = \"/w/stm\"\nprojects = [\"/w/stm/api\", \"/elsewhere/admin\"]\n\n[[workspace]]\npath = \"/w/oss\"\n",
        )
        .unwrap();
        assert!(old.is_legacy());
        let leaf = |p: &str| FolderCfg { path: p.into(), children: vec![] };
        let want = vec![
            FolderCfg { path: "/w/stm".into(), children: vec![leaf("/w/stm/api"), leaf("/elsewhere/admin")] },
            leaf("/w/oss"),
        ];
        assert_eq!(old.into_folders(), want);
    }

    #[test]
    fn nested_folders_round_trip() {
        let leaf = |p: &str| FolderCfg { path: p.into(), children: vec![] };
        let c = Config {
            folder: vec![
                FolderCfg { path: "~/w/oss".into(), children: vec![leaf("~/w/oss/node"), leaf("~/w/oss/rea")] },
                leaf("~/"),
            ],
            workspace: vec![],
        };
        let s = toml::to_string_pretty(&c).unwrap();
        assert!(!s.contains("workspace"), "{s}");
        let back: Config = toml::from_str(&s).unwrap();
        assert!(!back.is_legacy());
        assert_eq!(back.into_folders(), c.folder);
    }
}
