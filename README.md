<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="branding/kit/master/panocraft-horizontal-dark.svg">
    <img alt="PanoCraft" src="branding/kit/master/panocraft-horizontal.svg" width="360">
  </picture>
</h1>

**Assemblage de panoramas photo et vidéo pour Windows : une alternative moderne et gratuite à Microsoft ICE.**
Le moteur d'assemblage est [Hugin](https://hugin.sourceforge.io/), piloté automatiquement.

- **Glisser-déposer → panorama.** Photos (JPEG, PNG, TIFF) ou **une vidéo** (MP4, MOV…).
- **Vidéo d'abord.** PanoCraft suit la rotation 3D de la caméra image par image et mesure son champ de vision. Il garde les images nettes qui couvrent tout ce que la vidéo a montré, quel que soit le trajet : allers-retours, rangées, vues vers le sol ou le ciel, tours de drone de la verticale au zénith.
- **Ciel bleu et mer lisse.** Un ciel uni n'offre aucun repère. Si la vidéo contient l'orientation de la nacelle (drones DJI), PanoCraft la lit et place ces images au bon endroit. Sinon, il laisse de côté ce qu'il ne peut pas situer, plutôt que de le placer au hasard.
- **360° et sphères.** Détection automatique du tour complet, fusion sans raccord gauche/droite, export équirectangulaire avec métadonnées *Photo Sphere* (GPano) reconnues par Google Photos et Facebook.
- **Projections simples :** Auto, Plane, Cylindrique, Sphérique, Panini, Mercator, Petite planète. Il suffit de glisser l'image pour la réorienter.
- **Recadrage automatique** (plus grand rectangle sans vide) ou cadre libre.
- **Remplir les zones vides :** bords et trous au milieu de l'image, par IA (**LaMa**, sur carte graphique via DirectML, sinon sur processeur) ou en mode rapide. Les trous isolés sont refaits à leur vraie résolution ; les zénith et nadir des sphères sont traités à part.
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
   align.rs      pto_gen → cpfind → cpclean → linefind → autooptimiser → pano_modify
                 (2e passe « prealigned » pour les vidéos : bouclage 360°, rangées)
   video.rs      ffmpeg, netteté, sélection par couverture de la sphère, extraction
   motion.rs     suivi de la rotation 3D de la caméra, mesure du champ de vision
   rot.rs        rotations 3D, conventions de Hugin, mise à niveau de l'horizon
   telemetry.rs  orientation de la nacelle enregistrée dans les vidéos DJI
   exposure.rs   harmonisation des couleurs entre les images d'une vidéo
   render.rs     nona + enblend (export)
   mend.rs       réparation des trous laissés par enblend
   sphere.rs     panorama fusionné gardé en sphère : changements de vue rapides
   file.rs       projets .panocraft (archive ZIP)
   blend.rs      fusion rapide de l'aperçu (verdandi en secours)
   project.rs    orchestration : sources → alignement → vue → aperçu → export
   crop.rs       recadrage automatique
   fill.rs       complétion (push-pull, tuiles LaMa, raccord 360°, pôles)
   lama.rs       ONNX Runtime (DirectML / CPU), téléchargement du modèle
   export.rs     JPEG + XMP GPano, PNG, TIFF
crates/panocraft-cli/  la même chaîne en ligne de commande
engine/        (généré) Hugin, enblend, ffmpeg, ONNX Runtime pour Windows
branding/      logo : brief, exploration, kit final (branding/kit, guide d'usage)
```

Les outils Hugin sont appelés comme programmes séparés. Ils travaillent dans `%LOCALAPPDATA%\PanoCraft\work`, sur des copies aux noms ASCII. Les aperçus sont calculés sur des images réduites. Seul l'export travaille en pleine résolution.

## Compiler

Prérequis Windows : Rust (stable), Node 22, PowerShell 7.

```powershell
pwsh scripts/fetch-engine.ps1          # télécharge Hugin, ffmpeg (stable), ONNX Runtime DirectML → engine/
cd ui; npm ci; cd ..
./ui/node_modules/.bin/tauri dev       # lancer en développement
./ui/node_modules/.bin/tauri build     # installateur → target/release/bundle/nsis/
```

La CI (`.github/workflows/build.yml`) exécute les tests et assemble des panoramas de test sous Linux et sous Windows. Elle produit aussi l'installateur à chaque push.

En ligne de commande (Linux avec `hugin-tools enblend ffmpeg`, ou Windows avec `PANOCRAFT_ENGINE=engine`) :

```sh
python3 scripts/make_test_data.py testdata          # jeux de test synthétiques (photos, sphère, vidéos)
cargo run --release -p panocraft-cli -- stitch testdata/video/loop360.mp4 -o boucle.jpg --fill fast
cargo run --release -p panocraft-cli -- stitch testdata/sphere/*.jpg -o sphere.jpg --crop all
```

Pour la complétion IA hors installateur, définissez `ORT_DYLIB_PATH` vers `onnxruntime.dll` ou `libonnxruntime.so`.

## Publier une version

Écrivez d'abord ce qui change dans [`CHANGELOG.md`](CHANGELOG.md), sous « Non publié », puis :

```sh
python3 scripts/bump-version.py patch   # ou minor, major, ou un numéro : 0.2.0
git commit -am "Version 0.1.2" && git push origin main
```

La CI fait le reste. Elle teste, construit l'installateur, puis crée le tag `v<version>` et la release GitHub, avec l'installateur et la section du changelog. Sans changelog pour cette version, elle échoue et ne publie rien. Un push sur `main` sans changement de version ne publie rien.

## Limites connues

- **Parallaxe :** des sujets proches, photographiés en déplaçant l'appareil, laissent des fantômes. C'est inhérent à l'assemblage par rotation.
- **Vidéo :** la qualité dépend de la source. Le *rolling shutter*, le flou de bougé et la compression réduisent la netteté. Les vidéos HDR (HLG/Dolby Vision) sont converties sans mappage de tons, donc avec des couleurs ternes.
- **Formats :** le HEIC/HEIF des iPhone n'est pas encore lu (exportez en JPEG). Le RAW non plus.
- **Complétion IA :** elle *invente* un contenu plausible. C'est excellent pour le ciel, le sol ou les textures, moins pour de grandes structures. Sans GPU DirectX 12, elle tourne sur le CPU : comptez quelques dizaines de secondes à quelques minutes.
- **Ciel sans nuage :** sans orientation enregistrée par l'appareil, les images qui ne montrent que du ciel bleu sont laissées de côté. Le haut du panorama reste alors vide ; le remplissage peut le compléter.
- **Objectif inconnu :** en photo, sans données EXIF ni choix d'objectif, le champ de vision est supposé, puis optimisé par Hugin. En vidéo, il est mesuré d'après le mouvement. Si la caméra bouge trop peu pour le mesurer, PanoCraft suppose 65°, puis Hugin l'optimise.

## Licences

PanoCraft est distribué sous **GPL-3.0-or-later** (voir `LICENSE`). Composants embarqués, avec leurs licences dans `LICENSES/` une fois installés :

| Composant | Licence |
|---|---|
| Hugin, enblend/enfuse | GPL-2.0-or-later |
| mimalloc (Android) | MIT |
| FFmpeg (build stable « essentials » de Gyan) | GPL-3.0 |
| ONNX Runtime, DirectML | MIT, licence DirectML de Microsoft |
| Modèle LaMa (téléchargé au premier usage) | Apache-2.0 |
