# Paquet construit à partir d'une arborescence préparée par packaging/stage.sh
Name:           musubi
Version:        %{musubi_version}
Release:        1%{?dist}
Summary:        Centre de contrôle Linux : réseau, partage, impression, son, jeux, entretien
License:        GPL-3.0-or-later AND GPL-3.0-only
Requires:       gtk4 >= 4.12
Requires:       libadwaita >= 1.5
Requires:       polkit
Requires:       dbus
Requires:       pulseaudio-utils

%description
Musubi rend accessibles les fonctions de Linux sans connaissances techniques :
je coche, ça fonctionne ; je décoche, ça se désactive. Accès à distance,
partage de dossiers, impression, son, jeux, sauvegarde et entretien, avec
historique et annulation de chaque modification.

%install
cp -a %{musubi_root}/. %{buildroot}/

%post
mkdir -p /var/lib/musubi /etc/musubi
systemctl daemon-reload >/dev/null 2>&1 || :
systemctl stop musubid.service >/dev/null 2>&1 || :
busctl call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus ReloadConfig >/dev/null 2>&1 || :
gtk-update-icon-cache -q -t /usr/share/icons/hicolor >/dev/null 2>&1 || :

%preun
if [ $1 -eq 0 ]; then
    systemctl stop musubid.service >/dev/null 2>&1 || :
fi

%postun
systemctl daemon-reload >/dev/null 2>&1 || :

%files
%license /usr/share/licenses/musubi/LICENSE
/usr/bin/musubi
/usr/bin/musubictl
/usr/bin/hashi
/usr/share/icons/hicolor/64x64/apps/hashi.png
/usr/libexec/musubi
/usr/share/musubi
/usr/lib/systemd/system/musubid.service
/usr/lib/systemd/user/musubi-precharge.service
/usr/share/dbus-1/system.d/org.musubi.Manager1.conf
/usr/share/dbus-1/system-services/org.musubi.Manager1.service
/usr/share/polkit-1/actions/org.musubi.policy
/usr/share/applications/org.musubi.Musubi.desktop
/usr/share/icons/hicolor/scalable/apps/org.musubi.Musubi.svg
/usr/share/kio/servicemenus/musubi-share.desktop
/usr/share/nemo/actions/musubi-share.nemo_action
/usr/share/nautilus-python/extensions/musubi_share.py
