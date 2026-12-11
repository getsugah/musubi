#!/usr/bin/env bash
# Musubi (結び) — installation, mise à jour et désinstallation.
#
#   ./install.sh                      installe tout (dépendances, compilation, fichiers système)
#   ./install.sh --modules tsunagu,inku   n'installe que ces modules (les autres restent disponibles)
#   ./install.sh --update             met à jour depuis le dépôt Git puis réinstalle
#   ./install.sh --uninstall [--purge]    désinstalle (--purge : historique et configuration aussi)
#   ./install.sh --module <id>        installe un module depuis la réserve
#   ./install.sh --remove-module <id> désinstalle un module
#
# Options : --prefix DIR (défaut /usr/local), --no-deps, --yes
set -euo pipefail

PREFIX=/usr/local
MODE=install
MODULES=""
NO_DEPS=0
YES=0
PURGE=0
TARGET_MODULE=""
SRC="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
MIN_RUST="1.92"
STATE_DIR=/var/lib/musubi
MANIFEST="$STATE_DIR/fichiers-installes"

say() { printf '\033[1;35m▸\033[0m %s\n' "$*"; }
ok() { printf '\033[1;32m✔\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33m▲\033[0m %s\n' "$*" >&2; }
die() { printf '\033[1;31m✖\033[0m %s\n' "$*" >&2; exit 1; }

usage() { sed -n '2,12p' "$0" | sed 's/^# \{0,1\}//'; exit 0; }

while [ $# -gt 0 ]; do
  case "$1" in
    --prefix) PREFIX="${2:?}"; shift ;;
    --prefix=*) PREFIX="${1#*=}" ;;
    --modules) MODULES="${2:?}"; shift ;;
    --modules=*) MODULES="${1#*=}" ;;
    --no-deps) NO_DEPS=1 ;;
    --yes|-y) YES=1 ;;
    --update) MODE=update ;;
    --uninstall) MODE=uninstall ;;
    --purge) PURGE=1 ;;
    --module) MODE=add-module; TARGET_MODULE="${2:?}"; shift ;;
    --remove-module) MODE=remove-module; TARGET_MODULE="${2:?}"; shift ;;
    -h|--help) usage ;;
    *) die "Option inconnue : $1 (voir --help)" ;;
  esac
  shift
done

PREFIX="${PREFIX%/}"
BINDIR="$PREFIX/bin"
LIBEXECDIR="$PREFIX/libexec/musubi"
DATADIR="$PREFIX/share/musubi"
SYSTEMD_DIR=/etc/systemd/system
[ "$PREFIX" = /usr ] && SYSTEMD_DIR=/usr/lib/systemd/system

if [ "$(id -u)" -eq 0 ]; then
  SUDO=""
  BUILD_USER="${SUDO_USER:-}"
else
  SUDO="sudo"
  BUILD_USER=""
  command -v sudo >/dev/null || die "sudo est nécessaire pour installer les fichiers système."
fi

confirm() {
  [ "$YES" -eq 1 ] && return 0
  [ -t 0 ] || return 0
  read -r -p "$1 [O/n] " r
  [[ -z "$r" || "$r" =~ ^[oOyY] ]]
}

# ───────────── Distribution ─────────────
. /etc/os-release
FAMILY=other
for id in $ID ${ID_LIKE:-}; do
  case "$id" in
    debian|ubuntu|linuxmint|pop) FAMILY=debian; break ;;
    fedora|rhel|centos|rocky|almalinux) FAMILY=fedora; break ;;
    opensuse*|suse|sles) FAMILY=suse; break ;;
    arch|manjaro|endeavouros|cachyos) FAMILY=arch; break ;;
  esac
done

install_deps() {
  [ "$NO_DEPS" -eq 1 ] && return
  say "Dépendances pour ${PRETTY_NAME:-$ID} (famille $FAMILY)"
  case "$FAMILY" in
    debian) $SUDO apt-get install -y -q libgtk-4-dev libadwaita-1-dev pkg-config gcc libc6-dev polkitd dbus curl ;;
    fedora) $SUDO dnf install -y gtk4-devel libadwaita-devel pkgconf-pkg-config gcc polkit dbus-daemon curl ;;
    suse) $SUDO zypper --non-interactive install gtk4-devel libadwaita-devel pkg-config gcc polkit dbus-1 curl ;;
    arch) $SUDO pacman -S --needed --noconfirm gtk4 libadwaita pkgconf gcc polkit curl ;;
    *) warn "Distribution non reconnue : installez GTK 4, libadwaita (développement), pkg-config, gcc et polkit." ;;
  esac
  ensure_rust
}

version_ge() { [ "$(printf '%s\n%s\n' "$2" "$1" | sort -V | head -1)" = "$2" ]; }

as_builder() {
  if [ -n "$BUILD_USER" ]; then sudo -u "$BUILD_USER" -H bash -lc "$*"; else bash -lc "$*"; fi
}

ensure_rust() {
  local v
  v="$(as_builder 'rustc --version 2>/dev/null' | awk '{print $2}')" || true
  if [ -n "$v" ] && version_ge "$v" "$MIN_RUST"; then
    ok "Rust $v"
    return
  fi
  if as_builder 'command -v rustup' >/dev/null 2>&1; then
    say "Mise à jour de Rust (rustup)…"
    as_builder 'rustup toolchain install stable --profile minimal && rustup default stable'
    return
  fi
  warn "Rust $MIN_RUST ou plus récent est nécessaire (trouvé : ${v:-aucun})."
  warn "Les distributions stables fournissent souvent une version trop ancienne ; rustup installe la version actuelle dans votre dossier personnel."
  if confirm "Installer Rust avec rustup (https://rustup.rs) ?"; then
    as_builder 'curl --proto =https --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal'
  else
    die "Installez Rust $MIN_RUST+ puis relancez ./install.sh."
  fi
}

# ───────────── Compilation ─────────────
build() {
  say "Compilation (quelques minutes la première fois)…"
  as_builder "cd '$SRC' && MUSUBI_PREFIX='$PREFIX' cargo build --release --locked --workspace"
  ok "Compilation terminée"
}

# ───────────── Installation des fichiers ─────────────
INSTALLED=()
put() { # put MODE SOURCE DESTINATION
  $SUDO install -Dm"$1" "$2" "$3"
  INSTALLED+=("$3")
}
put_subst() { # put_subst MODE SOURCE.in DESTINATION
  local tmp
  tmp="$(mktemp)"
  sed -e "s|@BINDIR@|$BINDIR|g" -e "s|@LIBEXECDIR@|$LIBEXECDIR|g" -e "s|@PREFIX@|$PREFIX|g" "$2" > "$tmp"
  $SUDO install -Dm"$1" "$tmp" "$3"
  rm -f "$tmp"
  INSTALLED+=("$3")
}

module_exec() { sed -n 's/^exec = "\(.*\)"/\1/p' "$1" | head -1; }
is_native() { grep -q '^\[backend\]' "$1"; }

selected() { # le module fait-il partie de la sélection ?
  [ -z "$MODULES" ] && return 0
  [[ ",$MODULES," == *",$1,"* ]]
}

install_files() {
  local rel="$SRC/target/release"
  say "Installation dans $PREFIX"
  put 755 "$rel/musubi" "$BINDIR/musubi"
  put 755 "$rel/musubictl" "$BINDIR/musubictl"
  put 755 "$rel/hashi" "$BINDIR/hashi"
  put 755 "$rel/musubid" "$LIBEXECDIR/musubid"

  # Réserve : tous les modules, pour pouvoir les (ré)installer depuis Musubi
  local m id exec
  for m in "$SRC"/data/modules/*.toml; do
    id="$(basename "$m" .toml)"
    put 644 "$m" "$DATADIR/store/$id/$id.toml"
    if is_native "$m"; then
      exec="$(module_exec "$m")"
      put 755 "$rel/$exec" "$DATADIR/store/$id/bin/$exec"
    fi
  done
  # Modules actifs
  for m in "$SRC"/data/modules/*.toml; do
    id="$(basename "$m" .toml)"
    selected "$id" || continue
    put 644 "$m" "$DATADIR/modules/$id.toml"
    if is_native "$m"; then
      exec="$(module_exec "$m")"
      put 755 "$rel/$exec" "$LIBEXECDIR/modules/$exec"
    fi
  done
  for i in "$SRC"/data/illustrations/banners/*.jpg; do
    put 644 "$i" "$DATADIR/illustrations/banners/$(basename "$i")"
  done
  for p in "$SRC"/data/profiles/*.toml; do
    put 644 "$p" "$DATADIR/profiles/$(basename "$p")"
  done

  # Moteur système : D-Bus, systemd, polkit
  put 644 "$SRC/data/dbus/org.musubi.Manager1.conf" /usr/share/dbus-1/system.d/org.musubi.Manager1.conf
  put_subst 644 "$SRC/data/dbus/org.musubi.Manager1.service.in" /usr/share/dbus-1/system-services/org.musubi.Manager1.service
  put_subst 644 "$SRC/data/systemd/musubid.service.in" "$SYSTEMD_DIR/musubid.service"
  put 644 "$SRC/data/polkit/org.musubi.policy" /usr/share/polkit-1/actions/org.musubi.policy

  # Bureau : lanceur, icône, menus contextuels des gestionnaires de fichiers
  put_subst 644 "$SRC/data/applications/org.musubi.Musubi.desktop.in" "$PREFIX/share/applications/org.musubi.Musubi.desktop"
  put 644 "$SRC/data/icons/org.musubi.Musubi.svg" "$PREFIX/share/icons/hicolor/scalable/apps/org.musubi.Musubi.svg"
  put_subst 755 "$SRC/data/integration/musubi-share.desktop.in" "$PREFIX/share/kio/servicemenus/musubi-share.desktop"
  put_subst 644 "$SRC/data/integration/musubi-share.nemo_action.in" "$PREFIX/share/nemo/actions/musubi-share.nemo_action"
  put_subst 644 "$SRC/data/integration/musubi_share.py.in" "$PREFIX/share/nautilus-python/extensions/musubi_share.py"
  put 644 "$SRC/crates/hashi/assets/hashi-64.png" "$PREFIX/share/icons/hicolor/64x64/apps/hashi.png"

  # Liste des fichiers pour la désinstallation (fusion avec l'existante)
  $SUDO mkdir -p "$STATE_DIR"
  { [ -f "$MANIFEST" ] && $SUDO cat "$MANIFEST"; printf '%s\n' "${INSTALLED[@]}"; } | sort -u | $SUDO tee "$MANIFEST.tmp" >/dev/null
  $SUDO mv "$MANIFEST.tmp" "$MANIFEST"
  printf 'prefix=%s\n' "$PREFIX" | $SUDO tee "$STATE_DIR/installation" >/dev/null
}

reload_system() {
  say "Rechargement de systemd, D-Bus et des caches du bureau"
  $SUDO systemctl daemon-reload || true
  # Le moteur en cours d'exécution utilise l'ancien binaire : l'arrêter (relancé à la demande)
  $SUDO systemctl stop musubid.service 2>/dev/null || true
  if command -v busctl >/dev/null; then
    $SUDO busctl call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus ReloadConfig >/dev/null 2>&1 || true
  fi
  command -v gtk-update-icon-cache >/dev/null && $SUDO gtk-update-icon-cache -q -t "$PREFIX/share/icons/hicolor" 2>/dev/null || true
  command -v update-desktop-database >/dev/null && $SUDO update-desktop-database -q "$PREFIX/share/applications" 2>/dev/null || true
}

check() {
  say "Vérification"
  if "$BINDIR/musubictl" version | grep -q '^musubid [0-9]'; then
    "$BINDIR/musubictl" version | sed 's/^/  /'
    ok "Le moteur système répond sur le bus D-Bus"
  else
    warn "Le moteur ne répond pas encore. Consultez : journalctl -u musubid"
  fi
}

uninstall() {
  [ -f "$MANIFEST" ] || die "Aucune installation de Musubi trouvée ($MANIFEST absent)."
  say "Désinstallation de Musubi"
  $SUDO systemctl stop musubid.service 2>/dev/null || true
  local f
  while IFS= read -r f; do
    [ -n "$f" ] && [ -e "$f" ] && $SUDO rm -f -- "$f"
  done < <($SUDO cat "$MANIFEST")
  # Dossiers propres à Musubi (y compris les modules ajoutés depuis l'interface)
  $SUDO rm -rf -- "$DATADIR" "$LIBEXECDIR"
  # Dossiers devenus vides
  for d in "$PREFIX/share/nautilus-python" "$PREFIX/share/nemo/actions" "$PREFIX/share/kio/servicemenus"; do
    [ -d "$d" ] && $SUDO find "$d" -depth -type d -empty -delete 2>/dev/null || true
  done
  $SUDO rm -f "$MANIFEST" "$STATE_DIR/installation"
  if [ "$PURGE" -eq 1 ]; then
    $SUDO rm -rf "$STATE_DIR" /etc/musubi
    ok "Historique, sauvegardes et configuration supprimés"
  else
    ok "Historique et sauvegardes conservés dans $STATE_DIR (--purge pour les supprimer)"
  fi
  reload_system
  ok "Musubi est désinstallé. Les réglages appliqués au système restent en place."
}

case "$MODE" in
  install)
    install_deps
    build
    install_files
    reload_system
    check
    ok "Musubi est installé : lancez « musubi » ou cherchez Musubi dans le menu des applications."
    ;;
  update)
    if [ -d "$SRC/.git" ] && command -v git >/dev/null; then
      say "Mise à jour des sources"
      as_builder "cd '$SRC' && git pull --ff-only"
    else
      warn "Pas de dépôt Git : réinstallation à partir des sources présentes."
    fi
    # Conserver la sélection de modules actuelle
    if [ -z "$MODULES" ] && [ -d "$DATADIR/modules" ]; then
      MODULES="$(find "$DATADIR/modules" -name '*.toml' -printf '%f\n' | sed 's/\.toml$//' | paste -sd, -)"
    fi
    install_deps
    build
    install_files
    reload_system
    check
    ok "Musubi est à jour."
    ;;
  uninstall) uninstall ;;
  add-module) "$BINDIR/musubictl" module install "$TARGET_MODULE" ;;
  remove-module) "$BINDIR/musubictl" module remove "$TARGET_MODULE" ;;
esac
