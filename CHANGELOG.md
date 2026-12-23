# Changelog

Ce qui change dans PanoCraft, version par version. Chaque release GitHub reprend la section de sa version.

Les changements à venir s'écrivent sous « Non publié » ; `scripts/bump-version.py` leur donne leur numéro et leur date.

## [Non publié]

## [0.6.0] - 2026-12-23

L'assemblage est refait en profondeur, sur Windows et sur Android : les images s'accordent maintenant au pixel près, les raccords ne se voient presque plus et le panorama est plus net.

### Améliorations

- **Les images s'emboîtent au pixel près.** PanoCraft compare les images partout où elles se recouvrent et corrige ce qui les séparait : la déformation de l'objectif, l'image penchée par un drone ou un téléphone qui tourne vite, et le décalage de ce qui est proche. Routes, barrages, sapins et bâtiments ne se cassent plus aux jonctions.
- **Des raccords invisibles.** Les coutures passent là où les images sont identiques et contournent ce qui a bougé : un passant n'est plus coupé en deux. Les différences de luminosité s'effacent progressivement.
- **Des vidéos plus nettes.** PanoCraft choisit d'abord les images enregistrées en entier dans la vidéo : elles contiennent jusqu'à deux fois plus de détails que les autres.
- **L'horizon de la mer reste droit et continu**, même face au soleil.
- **Photos sans focale enregistrée** (drones, captures, photos reçues par messagerie) : l'angle de vue est retrouvé, l'horizon n'ondule plus et un tour complet se referme.
- **Couleurs des photos plus fidèles**, avec correction des coins sombres.
- **Export plus rapide** : la fusion finale d'une sphère de 50 millions de pixels passe d'une minute et demie à une dizaine de secondes sur notre machine d'essai.
- L'aperçu et le fichier exporté sont assemblés exactement de la même façon.

### Corrections

- **Photos en noir et blanc** : elles s'assemblent, au lieu de s'arrêter sur une erreur.
- **Un petit trou au zénith ou au nadir** d'une sphère est complété automatiquement.
- Une photo recadrée parmi les autres ne déforme plus le panorama.

## [0.5.1] - 2026-12-22

Une correction pour les mises à jour sur Windows. Rien ne change sur Android.

### Corrections

- **Windows : la recherche de mises à jour fonctionne aussi derrière un antivirus ou un réseau d'entreprise** qui inspecte les connexions.

## [0.5.0] - 2026-12-22

PanoCraft arrive sur Android, avec le même moteur que sur Windows, et propose lui-même ses mises à jour.

### Nouveautés

- **PanoCraft sur Android** (10 ou plus récent, processeur 64 bits). Les panoramas sont gardés dans une bibliothèque, l'image se zoome à deux doigts et l'export va dans la galerie. Le calcul continue écran éteint, avec une notification.
- **Mise à jour depuis l'application**, sur Windows et sur Android. PanoCraft signale une nouvelle version sur l'écran d'accueil, montre ce qui change et l'installe si vous le demandez.
- **Photos HEIC** sur Android.

### Améliorations

- L'installateur Windows est plus léger.

### Corrections

- **Au recadrage, le fond ne devient plus noir en thème clair** quand le moteur web du système est ancien.

### Retiré

- **Le remplissage par IA.** Il ajoutait du bruit et demandait de télécharger 200 Mo. Le remplissage rapide, instantané et plus propre, le remplace partout, aussi dans vos anciens projets. Les 200 Mo déjà téléchargés sont effacés.

## [0.4.1] - 2026-12-22

Des exports sans traînée sombre.

### Corrections

- **Plus de traînée sombre sur un raccord dans l'image exportée.** Avec 12 photos ou moins, la fusion se trompait de temps en temps, alors que l'aperçu était parfait. PanoCraft le détecte et refait la fusion autrement. Les panoramas qui n'avaient pas ce défaut ne changent pas.

## [0.4.0] - 2026-12-22

Toute l'interface est refaite : le panorama occupe la fenêtre, les réglages flottent autour.

### Nouveautés

- **Thème clair ou sombre**, selon le réglage de Windows.
- **Début et fin d'une vidéo réglés sur la bande d'images**, avec lecture de la partie choisie.
- **Panneau d'export** (Ctrl+E) : format, qualité et taille, pendant que l'image montre le cadre exact qui sera enregistré.

### Améliorations

- Une seule barre en haut au lieu de deux. L'étape suivante (Assembler, puis Exporter) est toujours en haut à droite ; deux flèches mènent d'un écran à l'autre.
- Un panorama à 360° va d'un bord à l'autre de la fenêtre.
- La taille du cadre en pixels s'affiche pendant le recadrage.
- Les photos à assembler s'affichent plus grandes.
- Tous les choix se font aussi au clavier, avec les flèches.
- Les réglages de Windows sur le contraste élevé, la transparence et les animations sont respectés.

### Corrections

- Sur un petit écran, la fenêtre s'ouvre à la taille de la place disponible : les réglages du bas ne passent plus sous la barre des tâches.

## [0.3.0] - 2026-12-22

Onglets, projets à enregistrer, et une progression qui dit vraiment où elle en est.

### Nouveautés

- **Onglets** : chaque panorama a le sien. On peut en régler un pendant qu'un autre s'assemble.
- **Projets `.panocraft`** : images, assemblage et réglages dans un seul fichier. Il s'ouvre depuis l'application, par glisser-déposer ou d'un double-clic, sans rien recalculer.
- **Question à la fermeture** d'un onglet ou de l'application s'il reste du travail non enregistré.
- **Trous au milieu de l'image** : ils se remplissent à part, sans toucher aux bords (« Trous remplis »).

### Améliorations

- **Progression détaillée** : étapes, nombre d'images traitées, temps écoulé et restant. L'export ne reste plus bloqué à 0 %.
- **Réorienter le panorama ou changer de projection est bien plus rapide** : l'aperçu est recalculé sans tout réassembler.
- Les trous remplis par IA le sont presque à la pleine résolution de l'image.
- Projections « Petite planète » et « Panini » plus propres sur les panoramas complets.
- Écran d'accueil allégé.

### Corrections

- **Le remplissage par IA n'échoue plus avec DirectML** (carte graphique). Si la carte ne convient pas, il continue sur le processeur.
- L'export n'échoue plus quand une image se trouve hors du cadre.
- Les plus petits trous noirs laissés par la fusion sont réparés aussi.

## [0.2.1] - 2026-12-21

Plus de morceaux de ciel mal placés dans les vidéos.

### Améliorations

- **Vidéos de drones DJI** : l'orientation de la nacelle enregistrée dans la vidéo sert à placer le ciel et la mer, là où l'image n'offre aucun repère.
- L'export n'est plus ralenti quand l'ordinateur est occupé.

### Corrections

- Les images de ciel uni ne sont plus placées au hasard (second soleil, carrés de ciel aux bords nets). Celles dont la position reste inconnue sont laissées de côté.
- Plus de bandes de couleur dans le ciel : les écarts d'exposition entre les images d'une vidéo sont mieux corrigés.
- Les trous noirs que la fusion laissait parfois à la rencontre des raccords sont réparés.

## [0.2.0] - 2026-12-21

Les vidéos de drone, du sol au ciel, et un logo.

### Nouveautés

- **Suivi de la caméra en trois dimensions** : une vidéo peut regarder droit vers le sol ou vers le ciel. Avant, une grande partie du ciel était perdue.
- **Champ de vision mesuré dans la vidéo**, sans avoir à connaître l'objectif.
- Nouveau logo et nouvelles icônes.

### Améliorations

- Les images sont choisies pour couvrir tout ce que la vidéo a montré, sans laisser de trou.
- L'horizon est redressé et le ciel reste en haut.
- La carte graphique décode la vidéo pendant l'analyse, quand c'est possible.

## [0.1.1] - 2026-12-20

L'installation ne se bloque plus.

### Corrections

- **L'installateur n'échoue plus sur `ffmpeg.exe`** (« erreur d'écriture du fichier »). La version livrée, trop récente, était bloquée par des antivirus ; elle est remplacée par une version stable et répandue.
- Si un antivirus met quand même un outil en quarantaine, l'écran d'accueil l'indique et explique quoi faire.

## [0.1.0] - 2026-12-18

Première version.

> Son installateur peut échouer sur `ffmpeg.exe` : prenez la 0.1.1 ou une version plus récente.

### Nouveautés

- **Assemblage automatique** de photos (JPEG, PNG, TIFF) ou d'une vidéo, avec le moteur Hugin.
- **Vidéos filmées librement** : allers-retours, pauses, plusieurs rangées. PanoCraft choisit les images nettes et utiles.
- **Panoramas à 360° et sphères** détectés automatiquement, sans raccord entre la gauche et la droite. L'export est reconnu comme *Photo Sphere*.
- **Sept projections** (Auto, Plane, Cylindrique, Sphérique, Panini, Mercator, Petite planète) et réorientation en glissant l'image.
- **Recadrage** automatique sans zone vide, ou libre.
- **Remplissage des bords vides**, par IA (LaMa) ou en mode rapide.
- **Export** JPEG, PNG ou TIFF en pleine résolution, et projet Hugin pour les retouches.
- Tout se passe sur votre ordinateur : aucune photo n'est envoyée.
