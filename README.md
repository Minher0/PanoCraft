<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="branding/kit/master/panocraft-horizontal-dark.svg">
    <img alt="PanoCraft" src="branding/kit/master/panocraft-horizontal.svg" width="360">
  </picture>
</h1>

**Assemblage de panoramas photo et vidéo pour Windows et Android : une alternative moderne et gratuite à Microsoft ICE.**
Le moteur d'assemblage est [Hugin](https://hugin.sourceforge.io/), piloté automatiquement.

- **Glisser-déposer → panorama.** Photos (JPEG, PNG, TIFF) ou **une vidéo** (MP4, MOV…).
- **Vidéo d'abord.** PanoCraft suit la rotation 3D de la caméra image par image et mesure son champ de vision. Il garde les images nettes qui couvrent tout ce que la vidéo a montré, quel que soit le trajet : allers-retours, rangées, vues vers le sol ou le ciel, tours de drone de la verticale au zénith.
- **Ciel bleu et mer lisse.** Un ciel uni n'offre aucun repère. Si la vidéo contient l'orientation de la nacelle (drones DJI), PanoCraft la lit et place ces images au bon endroit. Sinon, il laisse de côté ce qu'il ne peut pas situer, plutôt que de le placer au hasard.
- **360° et sphères.** Détection automatique du tour complet, fusion sans raccord gauche/droite, export équirectangulaire avec métadonnées *Photo Sphere* (GPano) reconnues par Google Photos et Facebook.
- **Projections simples :** Auto, Plane, Cylindrique, Sphérique, Panini, Mercator, Petite planète. Il suffit de glisser l'image pour la réorienter.
- **Recadrage automatique** (plus grand rectangle sans vide) ou cadre libre.
- **Remplir les zones vides :** les bords et les trous au milieu de l'image prolongent en douceur ce qui les entoure, instantanément.
- **Onglets.** Plusieurs panoramas ouverts à la fois ; on peut en préparer un pendant qu'un autre s'assemble.
- **Projets `.panocraft`.** Tout est dans un seul fichier : images, assemblage, réglages. Il s'ouvre d'un double-clic, sans rien recalculer.
- **Progression détaillée :** étapes, nombre d'images traitées, temps écoulé et restant.
- **Clair ou sombre**, selon le réglage de Windows.
- **Export** JPEG, PNG, TIFF 16 bits, en pleine résolution ou réduit. Bouton « Projet Hugin… » pour les retouches expertes.

## Utilisation

1. Glissez des photos, une vidéo ou un dossier dans la fenêtre.
2. Vidéo : au besoin, réglez le début et la fin sur la bande d'images. Cliquez **Assembler**, en haut à droite.
3. **Projection** : choisissez une projection, glissez l'image pour la recentrer ou la redresser.
4. **Recadrage** : *Sans vide*, *Trous remplis* (s'il y a des trous au milieu de l'image) ou *Tout le contenu*, avec **Remplir le vide**.
5. **Exporter**, en haut à droite : format, qualité, taille.
6. La disquette (**Enregistrer**) garde le projet pour plus tard. PanoCraft le propose aussi à la fermeture.

| Raccourci | Action |
|---|---|
| Ctrl+T / Ctrl+W | nouvel onglet / fermer l'onglet |
| Ctrl+Tab | onglet suivant |
| Ctrl+O | ouvrir un projet |
| Ctrl+S / Ctrl+Maj+S | enregistrer / enregistrer sous |
| Ctrl+E | exporter |
| Échap | fermer l'export, annuler le calcul en cours |

Conseils de prise de vue :

- tournez autour de l'appareil, pas autour du sujet ;
- gardez 30 à 50 % de recouvrement entre les photos ;
- en vidéo, balayez lentement et régulièrement.

Pour une sphère complète, faites une rangée à l'horizon, une vers le haut, une vers le bas, puis le zénith et le nadir.

## Architecture

```
ui/            Interface Svelte 5 (WebView2)        ─┐
src-tauri/     Application Tauri 2 (commandes, événements de progression)
crates/panocore/  Cœur Rust, testable sans interface ─┘
   pto.rs        lecture/écriture des projets Hugin (.pto)
   engine.rs     découverte et exécution des outils (annulation, sans fenêtre console)
   align.rs      pto_gen → cpfind → cpclean → placement → accord → pano_modify
   place.rs      placement des photos, recherche de l'angle de vue
   refine.rs     accord au pixel près : objectif, capteur, parallaxe
                 (2e passe « prealigned » pour les vidéos : bouclage 360°, rangées)
   video.rs      ffmpeg, netteté, sélection par couverture de la sphère, extraction
   motion.rs     suivi de la rotation 3D de la caméra, mesure du champ de vision
   rot.rs        rotations 3D, conventions de Hugin, mise à niveau de l'horizon
   telemetry.rs  orientation de la nacelle enregistrée dans les vidéos DJI
   exposure.rs   harmonisation des couleurs entre les images d'une vidéo
   render.rs     nona + fusion (enblend en secours)
   merge.rs      coutures (cut.rs) et fondu multi-échelle
   mend.rs       réparation des trous laissés par enblend
   sphere.rs     panorama fusionné gardé en sphère : changements de vue rapides
   file.rs       projets .panocraft (archive ZIP)
   blend.rs      fusion rapide de l'aperçu (verdandi en secours)
   project.rs    orchestration : sources → alignement → vue → aperçu → export
   crop.rs       recadrage automatique
   fill.rs       remplissage des zones vides (push-pull, raccord 360°)
   update.rs     recherche et téléchargement des mises à jour
   export.rs     JPEG + XMP GPano, PNG, TIFF
crates/panocraft-cli/  la même chaîne en ligne de commande
engine/        (généré) Hugin, enblend, ffmpeg pour Windows
branding/      logo : brief, exploration, kit final (branding/kit, guide d'usage)
```

Les outils Hugin sont appelés comme programmes séparés. Ils travaillent dans `%LOCALAPPDATA%\PanoCraft\work`, sur des copies aux noms ASCII. Les aperçus sont calculés sur des images réduites. Seul l'export travaille en pleine résolution.

## Compiler

Prérequis Windows : Rust (stable), Node 22, PowerShell 7.

```powershell
pwsh scripts/fetch-engine.ps1          # télécharge Hugin, ffmpeg (stable) → engine/
cd ui; npm ci; cd ..
./ui/node_modules/.bin/tauri dev       # lancer en développement
./ui/node_modules/.bin/tauri build     # installateur → target/release/bundle/nsis/
```

La CI (`.github/workflows/build.yml`) exécute les tests et assemble des panoramas de test sous Linux et sous Windows. Elle produit aussi l'installateur à chaque push. Une étape ne tourne que si un fichier dont elle dépend a changé depuis sa dernière réussite (`scripts/ci_plan.py`) : pousser sur `main` une version déjà testée sur une branche la publie aussitôt. Avec `[essai]` dans le message d'un commit sur une branche `claude/…`, seul l'APK est construit.

En ligne de commande (Linux avec `hugin-tools enblend ffmpeg`, ou Windows avec `PANOCRAFT_ENGINE=engine`) :

```sh
python3 scripts/make_test_data.py testdata          # jeux de test synthétiques (photos, sphère, vidéos)
cargo run --release -p panocraft-cli -- stitch testdata/video/loop360.mp4 -o boucle.jpg --fill fast
cargo run --release -p panocraft-cli -- stitch testdata/sphere/*.jpg -o sphere.jpg --crop all
```

## Publier une version

Écrivez d'abord ce qui change dans [`CHANGELOG.md`](CHANGELOG.md), sous « Non publié », puis :

```sh
python3 scripts/bump-version.py patch   # ou minor, major, ou un numéro : 0.2.0
git commit -am "Version 0.1.2" && git push origin main
```

La CI fait le reste. Elle teste, construit l'installateur Windows et l'application Android, puis crée le tag `v<version>` et la release GitHub, avec les deux fichiers et la section du changelog. Les applications installées proposent alors la mise à jour. Sans changelog pour cette version, elle échoue et ne publie rien. Un push sur `main` sans changement de version ne publie rien.

L'application Android est signée avec la clé du secret GitHub `ANDROID_KEY` (une ligne : `mot de passe:keystore PKCS12 en base 64`, alias `panocraft`). Son empreinte publique est dans [`android/signature.sha256`](android/signature.sha256). Android refuse une mise à jour signée avec une autre clé : gardez-en une copie. Sans ce secret, rien n'est publié.

## Android

Le code est le même que sur Windows (`crates/panocore`, `ui/`, `src-tauri/`) ; seules changent l'enveloppe de l'interface (`ui/src/Phone.svelte`) et la partie système (`src-tauri/src/android.rs`, `src-tauri/gen/android`). Les scripts de `android/` compilent Hugin, enblend et ffmpeg avec le NDK, à partir des mêmes versions des sources.

```sh
WORK=~/android-build android/build.sh && WORK=~/android-build android/jni.sh
./ui/node_modules/.bin/tauri android build --apk --target aarch64
```

## Vie privée

Vos images ne quittent jamais l'appareil. PanoCraft ne contacte Internet qu'au démarrage, pour demander à GitHub s'il existe une version plus récente, et pour la télécharger si vous l'acceptez.

## Limites connues

- **Parallaxe :** les petits décalages sont corrigés, mais un sujet à moins d'un mètre ou deux, photographié en déplaçant l'appareil, peut garder une cassure. Aucune photo ne le montre du même endroit.
- **Vidéo :** la qualité dépend de la source. Le *rolling shutter*, le flou de bougé et la compression réduisent la netteté. Les vidéos HDR (HLG/Dolby Vision) sont converties sans mappage de tons, donc avec des couleurs ternes.
- **Formats :** sur Windows, le HEIC/HEIF n'est pas encore lu (exportez en JPEG). Sur Android, il l'est. Le RAW n'est lu nulle part.
- **Ciel sans nuage :** sans orientation enregistrée par l'appareil, les images qui ne montrent que du ciel bleu sont laissées de côté. Le haut du panorama reste alors vide ; le remplissage peut le compléter.
- **Objectif inconnu :** en photo, sans données EXIF ni choix d'objectif, le champ de vision est supposé, puis optimisé par Hugin. En vidéo, il est mesuré d'après le mouvement. Si la caméra bouge trop peu pour le mesurer, PanoCraft suppose 65°, puis Hugin l'optimise.

## Licences

PanoCraft est distribué sous **GPL-3.0-or-later** (voir `LICENSE`). Composants embarqués, avec leurs licences dans `LICENSES/` une fois installés :

| Composant | Licence |
|---|---|
| Hugin, enblend/enfuse | GPL-2.0-or-later |
| mimalloc (Android) | MIT |
| FFmpeg (build stable « essentials » de Gyan) | GPL-3.0 |
