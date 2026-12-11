# Illustrations des en-têtes

Bandeaux 3:1 (2172 × 724 px) affichés en fond des en-têtes de pages, à droite,
avec un fondu vers la couleur du fond à gauche pour laisser le texte lisible.

| Fichier | Page |
| --- | --- |
| `banners/accueil.jpg` | Vue d'ensemble |
| `banners/tsunagu.jpg` | Tsunagu (réseau et partage) |
| `banners/hashi.jpg` | Hashi (transferts) |
| `banners/inku.jpg` | Inku (impression et numérisation) |
| `banners/hibiki.jpg` | Hibiki (son) |
| `banners/sobi.jpg` | Sōbi (appareils) |

Les modules sans illustration (Kaeru, Kadō, Mamori, Gaming, GameShift) gardent
un en-tête neutre. Pour en ajouter une : déposer `banners/<identifiant>.jpg`.

- Installées dans `/usr/share/musubi/illustrations/banners/` par les paquets
  `.deb` et `.rpm`, et par `install.sh`.
- Converties depuis les PNG d'origine en JPEG qualité 92 (15,5 Mo → 2,6 Mo,
  images opaques, différence invisible).
- Chargées comme fond CSS (`background-size: cover`, calées à droite) : GTK ne
  les décode qu'une fois et elles n'influencent pas la taille des pages.
- Désactivables : Paramètres de Musubi › Illustrations (préférence `decor=off`).

**Licence** : les illustrations de ce dossier, créées pour Musubi par getsugah,
sont publiées sous licence Creative Commons Attribution - Partage dans les mêmes
conditions 4.0 International (CC BY-SA 4.0) :
<https://creativecommons.org/licenses/by-sa/4.0/deed.fr>. Vous pouvez les
réutiliser et les modifier en citant « Musubi, getsugah » et en partageant vos
versions sous la même licence. Le code de Musubi reste sous GPL-3.0-or-later.
