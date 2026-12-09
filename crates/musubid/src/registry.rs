//! Modules installés, réserve de modules et configuration système.

use musubi_core::manifest::{self, ModuleEntry, ModuleKind, ModuleManifest, ModuleStatus};
use musubi_core::paths;
use serde::{Deserialize, Serialize};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

/// Dossiers utilisés par le registre (injectables pour les tests).
#[derive(Debug, Clone)]
pub struct Dirs {
    pub modules: PathBuf,
    pub module_bin: PathBuf,
    pub store: PathBuf,
    pub config: PathBuf,
    pub state: PathBuf,
}

impl Dirs {
    pub fn installed() -> Self {
        Dirs {
            modules: paths::modules_dir(),
            module_bin: paths::module_bin_dir(),
            store: paths::store_dir(),
            config: paths::system_config_dir(),
            state: paths::system_state_dir(),
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Config {
    #[serde(default)]
    disabled: Vec<String>,
    /// Installation par paquet : modules retirés par l'utilisateur (les fichiers
    /// appartiennent au gestionnaire de paquets et restent en place).
    #[serde(default)]
    removed: Vec<String>,
}

pub struct Registry {
    pub dirs: Dirs,
}

impl Registry {
    pub fn new(dirs: Dirs) -> Self {
        Registry { dirs }
    }

    fn config_path(&self) -> PathBuf {
        self.dirs.config.join("musubi.toml")
    }

    fn config(&self) -> Config {
        std::fs::read_to_string(self.config_path()).ok().and_then(|t| toml::from_str(&t).ok()).unwrap_or_default()
    }

    fn save_config(&self, c: &Config) -> Result<(), String> {
        std::fs::create_dir_all(&self.dirs.config).map_err(|e| e.to_string())?;
        let text = format!(
            "# Configuration système de Musubi (modifiée par l'interface)\n{}",
            toml::to_string(c).map_err(|e| e.to_string())?
        );
        std::fs::write(self.config_path(), text).map_err(|e| e.to_string())
    }

    /// Musubi installé par un paquet (.deb, .rpm) : ne jamais supprimer ses fichiers.
    pub fn packaged(&self) -> bool {
        self.dirs.modules.parent().is_some_and(|d| d.join("paquet").exists())
    }

    pub fn installed(&self) -> Vec<ModuleManifest> {
        let removed = self.config().removed;
        manifest::load_dir(&self.dirs.modules).0.into_iter().filter(|m| !removed.contains(&m.id)).collect()
    }

    /// Manifestes de la réserve : `store/<id>/<id>.toml`.
    pub fn store(&self) -> Vec<ModuleManifest> {
        let mut out = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&self.dirs.store) {
            for e in rd.flatten() {
                let id = e.file_name().to_string_lossy().into_owned();
                if let Ok(m) = ModuleManifest::load(&e.path().join(format!("{id}.toml")))
                    && m.id == id {
                        out.push(m);
                    }
            }
        }
        manifest::sort_manifests(&mut out);
        out
    }

    pub fn find(&self, id: &str) -> Option<ModuleManifest> {
        self.installed().into_iter().find(|m| m.id == id)
    }

    pub fn is_enabled(&self, id: &str) -> bool {
        !self.config().disabled.iter().any(|d| d == id)
    }

    /// Exécutable d'un module natif installé.
    pub fn backend(&self, m: &ModuleManifest) -> Option<PathBuf> {
        let ModuleKind::Native(b) = m.kind() else { return None };
        let p = self.dirs.module_bin.join(&b.exec);
        if p.is_file() {
            return Some(p);
        }
        paths::find_backend(&b.exec)
    }

    pub fn entries(&self) -> Vec<ModuleEntry> {
        let config = self.config();
        let store = self.store();
        let mut out: Vec<ModuleEntry> = self
            .installed()
            .into_iter()
            .map(|m| {
                let broken = match m.kind() {
                    ModuleKind::Native(b) if self.backend(&m).is_none() => Some(format!("Exécutable introuvable : {}", b.exec)),
                    _ => None,
                };
                ModuleEntry {
                    status: if config.disabled.contains(&m.id) { ModuleStatus::Disabled } else { ModuleStatus::Installed },
                    reinstallable: store.iter().any(|s| s.id == m.id),
                    app_path: None,
                    broken,
                    manifest: m,
                }
            })
            .collect();
        for s in store {
            if !out.iter().any(|e| e.manifest.id == s.id) {
                out.push(ModuleEntry { manifest: s, status: ModuleStatus::Available, reinstallable: true, app_path: None, broken: None });
            }
        }
        out
    }

    pub fn set_enabled(&self, id: &str, enabled: bool) -> Result<String, String> {
        let m = self.find(id).ok_or_else(|| format!("Module « {id} » non installé."))?;
        let mut c = self.config();
        c.disabled.retain(|d| d != id);
        if !enabled {
            c.disabled.push(id.to_string());
        }
        self.save_config(&c)?;
        Ok(format!("{} {}.", m.name, if enabled { "est affiché" } else { "est masqué" }))
    }

    /// Installe un module depuis la réserve locale.
    pub fn install(&self, id: &str) -> Result<String, String> {
        let mut c = self.config();
        if c.removed.iter().any(|r| r == id) {
            c.removed.retain(|r| r != id);
            c.disabled.retain(|d| d != id);
            self.save_config(&c)?;
            let name = self.find(id).map(|m| m.name).unwrap_or_else(|| id.to_string());
            return Ok(format!("{name} est installé."));
        }
        let m = self.store().into_iter().find(|m| m.id == id).ok_or_else(|| format!("Module « {id} » absent de la réserve."))?;
        let src = self.dirs.store.join(id);
        std::fs::create_dir_all(&self.dirs.modules).map_err(|e| e.to_string())?;
        if let ModuleKind::Native(b) = m.kind() {
            let bin = src.join("bin").join(&b.exec);
            if !bin.is_file() {
                return Err(format!("Exécutable absent de la réserve : {}", bin.display()));
            }
            std::fs::create_dir_all(&self.dirs.module_bin).map_err(|e| e.to_string())?;
            let dest = self.dirs.module_bin.join(&b.exec);
            let tmp = dest.with_extension("musubi-tmp");
            std::fs::copy(&bin, &tmp).map_err(|e| e.to_string())?;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
            std::fs::rename(&tmp, &dest).map_err(|e| e.to_string())?;
        }
        std::fs::copy(src.join(format!("{id}.toml")), self.dirs.modules.join(format!("{id}.toml"))).map_err(|e| e.to_string())?;
        let _ = self.set_enabled(id, true);
        Ok(format!("{} est installé.", m.name))
    }

    /// Désinstalle un module (il reste réinstallable depuis la réserve).
    pub fn remove(&self, id: &str) -> Result<String, String> {
        let m = self.find(id).ok_or_else(|| format!("Module « {id} » non installé."))?;
        if !self.store().iter().any(|s| s.id == id) {
            return Err(format!("{} n'a pas de copie dans la réserve : désinstallation refusée pour pouvoir le réinstaller.", m.name));
        }
        if self.packaged() {
            let mut c = self.config();
            c.disabled.retain(|d| d != id);
            c.removed.push(id.to_string());
            self.save_config(&c)?;
            return Ok(format!("{} est désinstallé. Les réglages déjà appliqués au système sont conservés.", m.name));
        }
        if let ModuleKind::Native(b) = m.kind()
            && !b.exec.contains('/') {
                let p = self.dirs.module_bin.join(&b.exec);
                if p.is_file() {
                    std::fs::remove_file(&p).map_err(|e| e.to_string())?;
                }
            }
        // Le manifeste peut porter un autre nom de fichier que l'identifiant
        if let Ok(rd) = std::fs::read_dir(&self.dirs.modules) {
            for e in rd.flatten() {
                if ModuleManifest::load(&e.path()).is_ok_and(|x| x.id == id) {
                    std::fs::remove_file(e.path()).map_err(|e| e.to_string())?;
                }
            }
        }
        Ok(format!("{} est désinstallé. Les réglages déjà appliqués au système sont conservés.", m.name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(id: &str) -> String {
        format!(
            "id = \"{id}\"\nname = \"{id}\"\ntitle = \"T\"\nsummary = \"S\"\nicon = \"x\"\ncolor = \"#000000\"\ncategory = \"system\"\n[backend]\nexec = \"musubi-module-{id}\"\n"
        )
    }

    fn setup() -> (tempfile::TempDir, Registry) {
        let d = tempfile::tempdir().unwrap();
        let dirs = Dirs {
            modules: d.path().join("modules"),
            module_bin: d.path().join("bin"),
            store: d.path().join("store"),
            config: d.path().join("etc"),
            state: d.path().join("state"),
        };
        for id in ["alpha", "beta"] {
            let s = dirs.store.join(id);
            std::fs::create_dir_all(s.join("bin")).unwrap();
            std::fs::write(s.join(format!("{id}.toml")), manifest(id)).unwrap();
            std::fs::write(s.join("bin").join(format!("musubi-module-{id}")), "#!/bin/sh\n").unwrap();
        }
        (d, Registry::new(dirs))
    }

    #[test]
    fn install_disable_remove_cycle() {
        let (_d, r) = setup();
        assert!(r.entries().iter().all(|e| e.status == ModuleStatus::Available));
        r.install("alpha").unwrap();
        let e = r.entries();
        let a = e.iter().find(|e| e.manifest.id == "alpha").unwrap();
        assert_eq!(a.status, ModuleStatus::Installed);
        assert!(a.broken.is_none() && a.reinstallable);
        r.set_enabled("alpha", false).unwrap();
        assert!(!r.is_enabled("alpha"));
        assert_eq!(r.entries().iter().find(|e| e.manifest.id == "alpha").unwrap().status, ModuleStatus::Disabled);
        r.remove("alpha").unwrap();
        assert!(r.find("alpha").is_none());
        assert!(!r.dirs.module_bin.join("musubi-module-alpha").exists());
        assert!(r.install("gamma").is_err());
    }

    #[test]
    fn packaged_removal_keeps_files() {
        let (_d, r) = setup();
        r.install("alpha").unwrap();
        std::fs::write(r.dirs.modules.parent().unwrap().join("paquet"), "").unwrap();
        assert!(r.packaged());
        r.remove("alpha").unwrap();
        assert!(r.find("alpha").is_none(), "retiré de l'affichage");
        assert!(r.dirs.module_bin.join("musubi-module-alpha").exists(), "fichiers du paquet conservés");
        assert_eq!(r.entries().iter().find(|e| e.manifest.id == "alpha").unwrap().status, ModuleStatus::Available);
        r.install("alpha").unwrap();
        assert!(r.find("alpha").is_some());
    }

    #[test]
    fn refuses_removal_without_store_copy() {
        let (_d, r) = setup();
        r.install("beta").unwrap();
        std::fs::remove_dir_all(r.dirs.store.join("beta")).unwrap();
        assert!(r.remove("beta").is_err());
    }
}
