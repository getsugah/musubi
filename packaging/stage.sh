#!/usr/bin/env bash
# Musubi — dépose les fichiers installés dans une arborescence (paquets .deb/.rpm).
# Usage : stage.sh <dossier des binaires> <racine de destination> [préfixe, défaut /usr]
set -euo pipefail
BIN="$1"
DEST="$2"
PREFIX="${3:-/usr}"
SRC="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BINDIR="$PREFIX/bin"
LIBEXECDIR="$PREFIX/libexec/musubi"
DATADIR="$PREFIX/share/musubi"
UNITDIR="$PREFIX/lib/systemd/system"

put() { install -Dm"$1" "$2" "$DEST$3"; }
put_subst() {
  install -d "$(dirname "$DEST$3")"
  sed -e "s|@BINDIR@|$BINDIR|g" -e "s|@LIBEXECDIR@|$LIBEXECDIR|g" -e "s|@PREFIX@|$PREFIX|g" "$2" > "$DEST$3"
  chmod "$1" "$DEST$3"
}
module_exec() { sed -n 's/^exec = "\(.*\)"/\1/p' "$1" | head -1; }
is_native() { grep -q '^\[backend\]' "$1"; }

put 755 "$BIN/musubi" "$BINDIR/musubi"
put 755 "$BIN/musubictl" "$BINDIR/musubictl"
put 755 "$BIN/hashi" "$BINDIR/hashi"
put 755 "$BIN/musubid" "$LIBEXECDIR/musubid"

for m in "$SRC"/data/modules/*.toml; do
  id="$(basename "$m" .toml)"
  put 644 "$m" "$DATADIR/modules/$id.toml"
  put 644 "$m" "$DATADIR/store/$id/$id.toml"
  if is_native "$m"; then
    exec="$(module_exec "$m")"
    put 755 "$BIN/$exec" "$LIBEXECDIR/modules/$exec"
    # La réserve pointe vers le même exécutable (pas de doublon dans le paquet)
    install -d "$DEST$DATADIR/store/$id/bin"
    ln -sf "$LIBEXECDIR/modules/$exec" "$DEST$DATADIR/store/$id/bin/$exec"
  fi
done
for i in "$SRC"/data/illustrations/banners/*.jpg; do
  put 644 "$i" "$DATADIR/illustrations/banners/$(basename "$i")"
done
for p in "$SRC"/data/profiles/*.toml; do
  put 644 "$p" "$DATADIR/profiles/$(basename "$p")"
done
# Marqueur : les fichiers appartiennent au gestionnaire de paquets
install -d "$DEST$DATADIR"
echo "Installé par un paquet : les modules retirés sont masqués, leurs fichiers restent en place." > "$DEST$DATADIR/paquet"

put 644 "$SRC/data/dbus/org.musubi.Manager1.conf" /usr/share/dbus-1/system.d/org.musubi.Manager1.conf
put_subst 644 "$SRC/data/dbus/org.musubi.Manager1.service.in" /usr/share/dbus-1/system-services/org.musubi.Manager1.service
put_subst 644 "$SRC/data/systemd/musubid.service.in" "$UNITDIR/musubid.service"
put_subst 644 "$SRC/data/systemd/musubi-precharge.service.in" "$PREFIX/lib/systemd/user/musubi-precharge.service"
put 644 "$SRC/data/polkit/org.musubi.policy" /usr/share/polkit-1/actions/org.musubi.policy

put_subst 644 "$SRC/data/applications/org.musubi.Musubi.desktop.in" "$PREFIX/share/applications/org.musubi.Musubi.desktop"
put 644 "$SRC/data/icons/org.musubi.Musubi.svg" "$PREFIX/share/icons/hicolor/scalable/apps/org.musubi.Musubi.svg"
put_subst 755 "$SRC/data/integration/musubi-share.desktop.in" "$PREFIX/share/kio/servicemenus/musubi-share.desktop"
put_subst 644 "$SRC/data/integration/musubi-share.nemo_action.in" "$PREFIX/share/nemo/actions/musubi-share.nemo_action"
put_subst 644 "$SRC/data/integration/musubi_share.py.in" "$PREFIX/share/nautilus-python/extensions/musubi_share.py"
put 644 "$SRC/crates/hashi/assets/hashi-64.png" "$PREFIX/share/icons/hicolor/64x64/apps/hashi.png"
put 644 "$SRC/LICENSE" "$PREFIX/share/licenses/musubi/LICENSE"
