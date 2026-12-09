//! Exécution des modules (processus enfants) et lecture de leurs événements.
//! Utilisé par le moteur système et par les interfaces (éléments personnels).

use crate::protocol::{Event, Outcome};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const SAFE_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

/// Environnement transmis aux modules.
pub struct Env {
    pub caller_uid: Option<u32>,
    pub backup_dir: Option<String>,
    /// Mode développement : conserver l'environnement du moteur.
    pub inherit: bool,
}

fn command(exec: &Path, args: &[&str], env: &Env) -> Command {
    let mut c = Command::new(exec);
    c.args(args);
    if !env.inherit {
        c.env_clear().env("PATH", SAFE_PATH).env("HOME", "/root");
    }
    c.env("LANG", "C.UTF-8").env("MUSUBI_JSON", "1");
    if let Some(uid) = env.caller_uid {
        c.env("MUSUBI_CALLER_UID", uid.to_string());
    }
    if let Some(b) = &env.backup_dir {
        c.env("MUSUBI_BACKUP_DIR", b);
    }
    c
}

/// Commande courte (`describe`, `state`) : sortie JSON complète, délai borné.
pub fn query(exec: &Path, args: &[&str], env: &Env, timeout: Duration) -> Result<String, String> {
    let mut child = command(exec, args, env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Lancement de {} impossible : {e}", exec.display()))?;
    let stdout = child.stdout.take().expect("stdout");
    let stderr = child.stderr.take().expect("stderr");
    let t_out = std::thread::spawn(move || std::io::read_to_string(stdout).unwrap_or_default());
    let t_err = std::thread::spawn(move || std::io::read_to_string(stderr).unwrap_or_default());
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if start.elapsed() < timeout => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("Le module ne répond pas ({} s).", timeout.as_secs()));
            }
        }
    };
    let out = t_out.join().unwrap_or_default();
    let err = t_err.join().unwrap_or_default();
    if status.success() {
        Ok(out)
    } else {
        Err(format!("Le module a échoué : {}", err.trim()))
    }
}

/// Commande longue (`apply`, `run`) : transmet chaque événement de progression
/// et renvoie le résultat final. `input` est écrit sur l'entrée standard.
pub fn execute(exec: &Path, args: &[&str], input: Option<&str>, env: &Env, mut on_progress: impl FnMut(&Event)) -> Outcome {
    let mut child = match command(exec, args, env)
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return Outcome::failure(format!("Lancement du module impossible : {e}"), None),
    };
    if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
        let _ = stdin.write_all(text.as_bytes());
    }
    let stderr = child.stderr.take().expect("stderr");
    let t_err = std::thread::spawn(move || std::io::read_to_string(stderr).unwrap_or_default());
    let mut result = None;
    if let Some(stdout) = child.stdout.take() {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            match serde_json::from_str::<Event>(&line) {
                Ok(Event::Result(o)) => result = Some(o),
                Ok(e) => on_progress(&e),
                Err(_) => {}
            }
        }
    }
    let _ = child.wait();
    let err = t_err.join().unwrap_or_default();
    result.unwrap_or_else(|| {
        let tail: Vec<&str> = err.lines().rev().take(8).collect::<Vec<_>>().into_iter().rev().collect();
        Outcome::failure("Le module s'est arrêté sans donner de résultat.", Some(tail.join("\n")))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Script de test lancé par `/bin/sh` : exécuter directement un fichier tout juste
    /// écrit échoue parfois (« Text file busy ») quand d'autres tests créent des processus.
    fn script(dir: &Path, name: &str, body: &str) -> String {
        let p = dir.join(name);
        std::fs::write(&p, format!("{body}\n")).unwrap();
        p.to_string_lossy().into_owned()
    }

    fn sh() -> &'static Path {
        Path::new("/bin/sh")
    }

    fn env() -> Env {
        Env { caller_uid: Some(1000), backup_dir: None, inherit: false }
    }

    #[test]
    fn execute_reads_progress_and_result() {
        let d = tempfile::tempdir().unwrap();
        let exec = script(
            d.path(),
            "mod.sh",
            r#"read v; echo '{"type":"progress","message":"étape"}'; echo "bruit"; echo "{\"type\":\"result\",\"ok\":true,\"message\":\"$MUSUBI_CALLER_UID:$v\"}""#,
        );
        let mut seen = vec![];
        let o = execute(sh(), &[&exec, "apply", "x", "-"], Some("true\n"), &env(), |e| seen.push(e.clone()));
        assert!(o.ok);
        assert_eq!(o.message, "1000:true");
        assert_eq!(seen.len(), 1);
    }

    #[test]
    fn failures_are_reported() {
        let d = tempfile::tempdir().unwrap();
        let exec = script(d.path(), "panne.sh", "echo panne >&2; exit 3");
        let o = execute(sh(), &[&exec], None, &env(), |_| {});
        assert!(!o.ok && o.detail.unwrap().contains("panne"));
        assert!(query(sh(), &[&exec], &env(), Duration::from_secs(2)).unwrap_err().contains("panne"));
        let slow = script(d.path(), "lent.sh", "sleep 5");
        assert!(query(sh(), &[&slow], &env(), Duration::from_millis(200)).unwrap_err().contains("ne répond pas"));
    }
}
