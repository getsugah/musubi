//! Emplacements des fichiers de Musubi.
//!
//! Le préfixe est fixé à la compilation par `MUSUBI_PREFIX` (défaut `/usr/local`,
//! choisi par `install.sh`). En développement, les variables d'environnement
//! `MUSUBI_DATA_DIR` et `MUSUBI_LIBEXEC_DIR` remplacent les dossiers installés.
//! Le moteur système ne les lit que lorsqu'il tourne sur le bus de session.

use std::path::{Path, PathBuf};

pub const PREFIX: &str = match option_env!("MUSUBI_PREFIX") {
    Some(p) => p,
    None => "/usr/local",
};

fn env_dir(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Données en lecture seule : manifestes, profils, réserve de modules.
pub fn data_dir() -> PathBuf {
    env_dir("MUSUBI_DATA_DIR").unwrap_or_else(|| Path::new(PREFIX).join("share/musubi"))
}

/// Exécutables internes : moteur et modules.
pub fn libexec_dir() -> PathBuf {
    env_dir("MUSUBI_LIBEXEC_DIR").unwrap_or_else(|| Path::new(PREFIX).join("libexec/musubi"))
}

/// Manifestes des modules installés.
pub fn modules_dir() -> PathBuf {
    data_dir().join("modules")
}

/// Exécutables des modules installés.
pub fn module_bin_dir() -> PathBuf {
    libexec_dir().join("modules")
}

/// Réserve des modules disponibles à l'installation (copie locale).
pub fn store_dir() -> PathBuf {
    data_dir().join("store")
}

pub fn profiles_dir() -> PathBuf {
    data_dir().join("profiles")
}

/// État du moteur système : historique, sauvegardes de fichiers.
pub fn system_state_dir() -> PathBuf {
    env_dir("MUSUBI_STATE_DIR").unwrap_or_else(|| PathBuf::from("/var/lib/musubi"))
}

/// Configuration système de Musubi (modules désactivés…).
pub fn system_config_dir() -> PathBuf {
    env_dir("MUSUBI_CONFIG_DIR").unwrap_or_else(|| PathBuf::from("/etc/musubi"))
}

/// État propre à l'utilisateur : historique des réglages personnels.
pub fn user_state_dir() -> PathBuf {
    if let Some(d) = env_dir("XDG_STATE_HOME") {
        return d.join("musubi");
    }
    home_dir().join(".local/state/musubi")
}

/// Configuration propre à l'utilisateur (préférences de l'interface).
pub fn user_config_dir() -> PathBuf {
    if let Some(d) = env_dir("XDG_CONFIG_HOME") {
        return d.join("musubi");
    }
    home_dir().join(".config/musubi")
}

pub fn home_dir() -> PathBuf {
    env_dir("HOME").unwrap_or_else(|| PathBuf::from("/"))
}

/// Cherche l'exécutable d'un module : dossier des modules, puis dossier
/// libexec, puis `PATH` (pratique en développement : `target/debug`).
pub fn find_backend(name: &str) -> Option<PathBuf> {
    if name.contains('/') {
        let p = PathBuf::from(name);
        return p.is_file().then_some(p);
    }
    for dir in [module_bin_dir(), libexec_dir()] {
        let p = dir.join(name);
        if p.is_file() {
            return Some(p);
        }
    }
    which(name)
}

/// Recherche d'un exécutable dans le `PATH`.
pub fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(name)).find(|p| is_executable(p))
}

/// Recherche d'un exécutable dans un `PATH` système fixe (indépendant de
/// l'environnement, utilisé par le moteur root).
pub fn which_system(name: &str) -> Option<PathBuf> {
    ["/usr/local/sbin", "/usr/local/bin", "/usr/sbin", "/usr/bin", "/sbin", "/bin"]
        .iter()
        .map(|d| Path::new(d).join(name))
        .find(|p| is_executable(p))
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    p.metadata().map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}
