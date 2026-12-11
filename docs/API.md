# API de Musubi

Deux interfaces stables permettent de construire une autre interface (Qt6, web, applet…) ou un module :

1. **D-Bus** : le moteur système `org.musubi.Manager1` ;
2. **Protocole des modules** : la ligne de commande et les messages JSON de chaque `musubi-module-<id>`.

Version du protocole : `1` (propriété `Protocol` du moteur, champ `protocol` des schémas).

## 1. Moteur D-Bus

- Bus : système. Nom : `org.musubi.Manager1`. Objet : `/org/musubi/Manager1`. Interface : `org.musubi.Manager1`.
- Activation à la demande (D-Bus → systemd `musubid.service`), arrêt après 5 minutes d'inactivité.
- Toutes les valeurs structurées sont des chaînes JSON (types décrits plus bas).

### Lecture (sans autorisation)

| Méthode | Entrée | Sortie |
| --- | --- | --- |
| `Version()` | — | `s` version du moteur |
| `SystemInfo()` | — | `s` JSON `SystemInfo` |
| `ListModules()` | — | `s` JSON `[ModuleEntry]` |
| `Describe(module)` | `s` | `s` JSON `ModuleSchema` |
| `GetState(module)` | `s` | `s` JSON `ModuleState` (éléments `system` seulement) |
| `History(limit)` | `u` | `s` JSON `[HistoryEntry]`, le plus récent en premier |

Propriété : `Protocol` (`u`).

### Écriture (polkit)

Chaque méthode renvoie aussitôt un **identifiant de tâche** (`s`). Le résultat arrive par le signal `JobEvent`. Abonnez-vous au signal **avant** l'appel.

| Méthode | Entrée | Action polkit |
| --- | --- | --- |
| `Apply(module, item, value, label)` | `s s s s` — `value` en JSON (`true`, `"no"`, `42`) ; `label` regroupe dans l'historique (« Profil Jeux »), vide sinon | `org.musubi.configure` |
| `RunAction(module, item, input, label)` | `s s s s` — `input` en JSON (`null` ou une chaîne) | `org.musubi.configure` |
| `Undo(entry)` | `s` identifiant d'historique | `org.musubi.configure` |
| `SetModuleEnabled(module, enabled)` | `s b` | `org.musubi.manage-modules` |
| `InstallModule(module)` | `s` (depuis la réserve) | `org.musubi.manage-modules` |
| `RemoveModule(module)` | `s` | `org.musubi.manage-modules` |

### Signal

`JobEvent(job: s, event: s)` — `event` est un `Event` JSON :

```json
{"type":"progress","message":"Installation : configuration de samba","fraction":0.82}
{"type":"result","ok":true,"message":"Partage Windows activé.","previous":false,"current":true,
 "changes":[{"kind":"packages_installed","packages":["samba"]},
            {"kind":"unit","unit":"smbd.service","enabled":true,"active":true}]}
```

Un refus polkit produit un `result` avec `ok: false`.

### Exemple (busctl)

```bash
busctl --system call org.musubi.Manager1 /org/musubi/Manager1 org.musubi.Manager1 GetState s tsunagu
busctl --system monitor org.musubi.Manager1 &
busctl --system call org.musubi.Manager1 /org/musubi/Manager1 org.musubi.Manager1 Apply ssss mamori fstrim true ""
```

### Éléments personnels

Les éléments de contexte `user` (son, dossiers partagés de l'utilisateur, GE-Proton…) ne passent **pas** par le moteur : l'interface lance elle-même l'exécutable du module avec les droits de l'utilisateur (protocole ci-dessous) et tient son historique dans `~/.local/state/musubi/history.jsonl` (même format `HistoryEntry`, `scope: "user"`). `GetState` du moteur ne renvoie que les éléments `system` : fusionnez avec `state --scope user`.

## 2. Protocole des modules

Un module est un exécutable. Emplacements : `$PREFIX/libexec/musubi/modules/` (installés), manifestes dans `$PREFIX/share/musubi/modules/<id>.toml`.

```
musubi-module-<id> describe                     → ModuleSchema (une ligne JSON)
musubi-module-<id> state [--scope system|user] [--item ID]   → ModuleState
musubi-module-<id> apply <item> <valeur|->      → événements (une ligne JSON chacun)
musubi-module-<id> run <item> [saisie|-]        → événements
```

- `-` : la valeur est lue sur l'entrée standard (obligatoire pour les mots de passe).
- Sortie JSON si `MUSUBI_JSON=1`, `--json`, ou si la sortie n'est pas un terminal ; texte lisible sinon (`--human`).
- `apply`/`run` émettent zéro ou plusieurs `progress`, puis exactement un `result`. Code de sortie 0 si `ok`.
- Variables transmises par le moteur : `MUSUBI_CALLER_UID` (utilisateur à l'origine), `MUSUBI_BACKUP_DIR` (sauvegardes de la tâche).
- Un élément `system` refuse `apply` sans les droits root.

### Types JSON

`ModuleSchema` :

```json
{"module":"tsunagu","protocol":1,"sections":[
  {"id":"remote","title":"Accès à distance","description":"…","level":"standard","items":[
    {"id":"ssh","title":"Accès à distance (SSH)","subtitle":"…","type":"toggle",
     "level":"standard","scope":"system","confirm_off":"Les sessions SSH en cours seront coupées…",
     "packages":["openssh-server"],"keywords":["ssh","sftp"]},
    {"id":"ssh_root","title":"Connexion du compte root","type":"choice",
     "options":[{"value":"no","label":"Interdite"}],"level":"advanced","scope":"system"},
    {"id":"share_folder","title":"Partager un dossier","type":"action","label":"Choisir…",
     "input":{"kind":"folder","prompt":"Dossier à partager"},"destructive":false,"scope":"user"}
  ]}
]}
```

Natures (`type`) : `toggle`, `choice` (`options`), `number` (`min`, `max`, `step`, `unit`), `text` (`placeholder`), `action` (`label`, `input` : `text`/`password`/`folder`/`file`, `destructive`), `info`, `list` (`empty`). Niveaux : `standard`, `advanced`, `hidden` (jamais affiché seul : appelé depuis une ligne de liste).

`ModuleState` :

```json
{"module":"tsunagu","items":{
  "ssh":{"value":true,"available":true,"detail":"En marche · port 22","health":"good"},
  "ssh_password":{"value":null,"available":false,"reason":"Activez d'abord l'accès à distance (SSH)."},
  "my_shares":{"rows":[{"title":"Musique","subtitle":"/home/a/Musique","value":"Accès libre",
     "action":{"item":"unshare","label":"Retirer","value":"Musique","destructive":true}}]}
}}
```

Santé : `neutral`, `good`, `warning`, `error`. Une ligne avec `action` appelle `apply` (élément réglable) ou `run` (action) de `action.item` avec `action.value`.

`Outcome` (dans `{"type":"result", …}`) : `ok`, `message`, `detail?`, `previous`, `current`, `changes[]`, `rows?`, `reload?`. `reload: true` signale que le schéma du module a changé (par exemple un écran détecté) : l'interface et le moteur le relisent.

`Change` (`kind`) : `packages_installed`, `packages_removed`, `unit`, `file` (`path`, `backup`), `file_removed`, `firewall`, `other` (`description`).

`HistoryEntry` : `id`, `time` (Unix), `scope`, `user`, `module`, `item`, `title`, `operation` (`apply`/`run`/`undo`), `group?`, `value`, `previous`, `ok`, `message`, `changes`, `undone`, `undo_of?`.

`ModuleEntry` : `manifest` (manifeste TOML en JSON), `status` (`installed`, `disabled`, `available`), `reinstallable`, `app_path?`, `broken?`.

## Manifeste de module

```toml
id = "tsunagu"                 # [a-z0-9-], 32 caractères au plus
name = "Tsunagu"
kanji = "繋ぐ"                  # facultatif
title = "Réseau et partage"
summary = "Accès à distance, partage de dossiers…"
description = "…"              # facultatif
icon = "network-workgroup-symbolic"
color = "#2f7fd8"
category = "network"           # network, devices, gaming, system, maintenance
order = 10
keywords = ["ssh", "samba"]

[backend]                      # module natif…
exec = "musubi-module-tsunagu"

# …ou application intégrée :
# [app]
# exec = ["gameshift"]
# appimage = ["GameShift*.AppImage"]
# install_hint = "…"
```
