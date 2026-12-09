//! Exécution de commandes système, avec une locale stable pour l'analyse
//! des sorties et des messages d'erreur lisibles.

use anyhow::{Result, anyhow};
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct Output {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    pub fn success(&self) -> bool {
        self.code == 0
    }
}

fn command(prog: &str, args: &[&str]) -> Command {
    let mut c = Command::new(prog);
    c.args(args)
        .env("LC_ALL", "C.UTF-8")
        .env("LANG", "C.UTF-8")
        .env("SYSTEMD_PAGER", "")
        .env("SYSTEMD_COLORS", "0")
        .stdin(Stdio::null());
    c
}

fn show(prog: &str, args: &[&str]) -> String {
    std::iter::once(prog).chain(args.iter().copied()).collect::<Vec<_>>().join(" ")
}

/// Lance une commande et capture sa sortie. Erreur seulement si elle ne peut pas démarrer.
pub fn run(prog: &str, args: &[&str]) -> Result<Output> {
    let out = command(prog, args)
        .output()
        .map_err(|e| anyhow!("Impossible de lancer « {} » : {e}", show(prog, args)))?;
    Ok(Output {
        code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    })
}

/// Même chose avec un délai maximal ; `None` si la commande ne répond pas à temps.
pub fn run_timeout(prog: &str, args: &[&str], timeout: Duration) -> Option<Output> {
    let mut child = command(prog, args).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().ok()?;
    let stdout = child.stdout.take()?;
    let stderr = child.stderr.take()?;
    let t_out = std::thread::spawn(move || std::io::read_to_string(stdout).unwrap_or_default());
    let t_err = std::thread::spawn(move || std::io::read_to_string(stderr).unwrap_or_default());
    let start = Instant::now();
    let code = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st.code().unwrap_or(-1),
            Ok(None) if start.elapsed() < timeout => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    Some(Output { code, stdout: t_out.join().unwrap_or_default(), stderr: t_err.join().unwrap_or_default() })
}

/// La commande réussit-elle ? (absente → `false`)
pub fn ok(prog: &str, args: &[&str]) -> bool {
    run(prog, args).map(|o| o.success()).unwrap_or(false)
}

/// Sortie standard si la commande réussit.
pub fn capture(prog: &str, args: &[&str]) -> Option<String> {
    run(prog, args).ok().filter(Output::success).map(|o| o.stdout)
}

/// Lance la commande et renvoie une erreur explicite si elle échoue.
pub fn check(prog: &str, args: &[&str]) -> Result<String> {
    let out = run(prog, args)?;
    if out.success() {
        Ok(out.stdout)
    } else {
        Err(failure(prog, args, out.code, &out.stderr, &out.stdout))
    }
}

fn failure(prog: &str, args: &[&str], code: i32, stderr: &str, stdout: &str) -> anyhow::Error {
    let text = if stderr.trim().is_empty() { stdout } else { stderr };
    let tail: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let tail = tail[tail.len().saturating_sub(6)..].join("\n");
    let technical = format!("La commande « {} » a échoué (code {code}).\n{tail}", show(prog, args));
    match plain_reason(&format!("{stderr}\n{stdout}")) {
        // Première ligne (affichée) : la cause en mots simples ; la suite reste pour « Détails »
        Some(reason) => anyhow!("{reason}\n{technical}"),
        None => anyhow!("{technical}"),
    }
}

/// Reconnaît les pannes courantes et les explique simplement, avec quoi faire.
pub fn plain_reason(output: &str) -> Option<&'static str> {
    let o = output.to_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|n| o.contains(n));
    if has(&["could not get lock", "unable to acquire the dpkg", "is held by process", "unable to lock", "waiting for process with pid", "failed to obtain the transaction lock", "system management is locked"]) {
        return Some("Une autre installation ou mise à jour est en cours. Réessayez dans quelques minutes, quand elle sera terminée.");
    }
    if has(&["temporary failure resolving", "could not resolve", "network is unreachable", "failed to fetch", "cannot download", "curl error", "could not connect", "connection timed out", "failed to download"]) {
        return Some("Impossible de joindre Internet ou le serveur de logiciels. Vérifiez la connexion, puis réessayez.");
    }
    if has(&["unable to locate package", "no match for argument", "has no installation candidate", "target not found", "not found in package names", "no provider of"]) {
        return Some("Ce logiciel n'est pas disponible dans les sources de logiciels de votre système.");
    }
    if has(&["no space left on device", "not enough free space", "disk quota exceeded"]) {
        return Some("Le disque est plein. Libérez de l'espace (Mamori → Libérer de l'espace), puis réessayez.");
    }
    if has(&["dpkg was interrupted", "you must manually run 'sudo dpkg --configure -a'"]) {
        return Some("Une installation précédente a été interrompue. Réparez-la avec Mamori → « Réparer les installations interrompues ».");
    }
    if has(&["permission denied", "operation not permitted"]) {
        return Some("Accès refusé par le système.");
    }
    None
}

/// Lance une commande en transmettant chaque ligne de sa sortie (stdout et
/// stderr fusionnés) à `on_line`. Erreur explicite en cas d'échec.
pub fn stream(prog: &str, args: &[&str], envs: &[(&str, &str)], mut on_line: impl FnMut(&str)) -> Result<()> {
    let mut c = command(prog, args);
    for (k, v) in envs {
        c.env(k, v);
    }
    let mut child = c
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| anyhow!("Impossible de lancer « {} » : {e}", show(prog, args)))?;
    let stderr = child.stderr.take().expect("stderr");
    let err_thread = std::thread::spawn(move || std::io::read_to_string(stderr).unwrap_or_default());
    let mut collected = String::new();
    if let Some(stdout) = child.stdout.take() {
        for line in BufReader::new(stdout).lines().map_while(|l| l.ok()) {
            on_line(&line);
            collected.push_str(&line);
            collected.push('\n');
            if collected.len() > 64 * 1024 {
                collected.drain(..32 * 1024);
            }
        }
    }
    let status = child.wait()?;
    let stderr = err_thread.join().unwrap_or_default();
    if status.success() {
        Ok(())
    } else {
        Err(failure(prog, args, status.code().unwrap_or(-1), &stderr, &collected))
    }
}

/// L'exécutable existe-t-il ? (PATH système fixe, puis PATH courant)
pub fn exists(prog: &str) -> bool {
    musubi_core::paths::which_system(prog).is_some() || musubi_core::paths::which(prog).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_and_reports_failures() {
        assert!(ok("true", &[]));
        assert!(!ok("false", &[]));
        assert!(!ok("musubi-commande-inexistante", &[]));
        assert_eq!(capture("echo", &["bonjour"]).as_deref(), Some("bonjour\n"));
        let err = check("sh", &["-c", "echo boum >&2; exit 3"]).unwrap_err().to_string();
        assert!(err.contains("code 3") && err.contains("boum"), "{err}");
    }

    #[test]
    fn plain_reasons() {
        assert!(plain_reason("E: Could not get lock /var/lib/dpkg/lock-frontend").unwrap().contains("autre installation"));
        assert!(plain_reason("Err:1 http://deb.debian.org Temporary failure resolving 'deb.debian.org'").unwrap().contains("Internet"));
        assert!(plain_reason("No match for argument: truc").unwrap().contains("pas disponible"));
        assert!(plain_reason("write error: No space left on device").unwrap().contains("plein"));
        assert_eq!(plain_reason("autre chose"), None);
        let err = check("sh", &["-c", "echo 'E: Unable to locate package zzz' >&2; exit 100"]).unwrap_err().to_string();
        assert!(err.starts_with("Ce logiciel n'est pas disponible"), "{err}");
        assert!(err.contains("code 100"), "le détail technique reste disponible");
    }

    #[test]
    fn timeout_kills_slow_commands() {
        assert!(run_timeout("sleep", &["5"], Duration::from_millis(100)).is_none());
        assert_eq!(run_timeout("echo", &["x"], Duration::from_secs(2)).unwrap().stdout, "x\n");
    }

    #[test]
    fn streams_lines() {
        let mut lines = Vec::new();
        stream("sh", &["-c", "echo a; echo b"], &[], |l| lines.push(l.to_string())).unwrap();
        assert_eq!(lines, ["a", "b"]);
    }
}
