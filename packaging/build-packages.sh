#!/usr/bin/env bash
# Musubi — construction des paquets.
#   packaging/build-packages.sh deb   → dist/musubi_<version>-1_amd64.deb (sur Debian/Ubuntu)
#   packaging/build-packages.sh rpm   → dist/musubi-<version>-1.<dist>.x86_64.rpm (sur Fedora, ou via podman)
#   packaging/build-packages.sh all   → les deux (le .rpm dans un conteneur Fedora si podman est présent)
#
# Variables : FEDORA_IMAGE (défaut registry.fedoraproject.org/fedora:44),
#             PODMAN (commande podman, options comprises).
set -euo pipefail
SRC="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$SRC/Cargo.toml" | head -1)"
DIST="$SRC/dist"
WHAT="${1:-all}"
FEDORA_IMAGE="${FEDORA_IMAGE:-registry.fedoraproject.org/fedora:44}"
PODMAN="${PODMAN:-podman}"
mkdir -p "$DIST"

build_release() { # binaires avec le préfixe /usr, dossier de compilation séparé
  (cd "$SRC" && MUSUBI_PREFIX=/usr CARGO_TARGET_DIR="$SRC/target/paquet" cargo build --release --locked --workspace)
}

build_deb() {
  command -v dpkg-deb >/dev/null || { echo "dpkg-deb absent : construisez le .deb sur Debian/Ubuntu." >&2; exit 1; }
  build_release
  local root="$SRC/target/paquet/deb-root"
  rm -rf "$root"
  bash "$SRC/packaging/stage.sh" "$SRC/target/paquet/release" "$root" /usr
  # Convention Debian : licence dans /usr/share/doc/<paquet>/copyright
  install -Dm644 "$SRC/LICENSE" "$root/usr/share/doc/musubi/copyright"
  rm -rf "$root/usr/share/licenses"
  install -d "$root/DEBIAN"
  for s in postinst prerm postrm; do install -m755 "$SRC/packaging/debian/$s" "$root/DEBIAN/$s"; done
  local size
  size="$(du -sk --exclude=DEBIAN "$root" | cut -f1)"
  cat > "$root/DEBIAN/control" <<EOF
Package: musubi
Version: $VERSION-1
Section: admin
Priority: optional
Architecture: amd64
Installed-Size: $size
Depends: libc6 (>= 2.38), libgcc-s1, libgtk-4-1 (>= 4.12), libadwaita-1-0 (>= 1.5), polkitd, dbus, pulseaudio-utils
Maintainer: Projet Musubi <musubi@localhost>
Description: centre de contrôle Linux simple
 Musubi rend accessibles les fonctions de Linux sans connaissances
 techniques : je coche, ça fonctionne ; je décoche, ça se désactive.
 Accès à distance, partage de dossiers, impression, son, jeux, sauvegarde
 et entretien, avec historique et annulation de chaque modification.
EOF
  dpkg-deb --root-owner-group -Zxz --build "$root" "$DIST/musubi_${VERSION}-1_amd64.deb" >/dev/null
  echo "$DIST/musubi_${VERSION}-1_amd64.deb"
}

build_rpm_here() {
  build_release
  local root="$SRC/target/paquet/rpm-root"
  rm -rf "$root"
  bash "$SRC/packaging/stage.sh" "$SRC/target/paquet/release" "$root" /usr
  rpmbuild -bb --quiet \
    --define "_topdir $SRC/target/paquet/rpmbuild" \
    --define "musubi_version $VERSION" \
    --define "musubi_root $root" \
    "$SRC/packaging/rpm/musubi.spec"
  find "$SRC/target/paquet/rpmbuild/RPMS" -name '*.rpm' -exec cp {} "$DIST/" \; -print
}

build_rpm() {
  if command -v rpmbuild >/dev/null && [ -f /etc/fedora-release ]; then
    build_rpm_here
    return
  fi
  # Conteneur Fedora : compilation avec les bibliothèques de Fedora
  local work
  work="$(mktemp -d)"
  rsync -a --exclude target --exclude dist --exclude .git "$SRC/" "$work/src/"
  $PODMAN run --rm -v "$work:/w:Z" "$FEDORA_IMAGE" bash -c '
    set -e
    dnf install -y -q gtk4-devel libadwaita-devel pkgconf-pkg-config gcc cargo rust rpm-build rsync >/dev/null
    cd /w/src && CARGO_HOME=/w/cargo bash packaging/build-packages.sh rpm-here'
  cp "$work"/src/dist/*.rpm "$DIST/"
  ls "$DIST"/*.rpm
  rm -rf "$work"
}

case "$WHAT" in
  deb) build_deb ;;
  rpm) build_rpm ;;
  rpm-here) build_rpm_here ;;
  all) build_deb; build_rpm ;;
  *) echo "Usage : $0 deb|rpm|all" >&2; exit 2 ;;
esac
