# PanoCraft — guide d'usage du logo

## 1. Le logo
**Idée :** les images d'un balayage à main levée, décalées, réunies par un horizon parfaitement droit. C'est ce que fait PanoCraft : il assemble des images irrégulières en un panorama droit.

**Versions** (dossier `master/`) :

| Fichier | Usage |
|---|---|
| `panocraft-horizontal.svg` | Logo principal, fonds clairs |
| `panocraft-horizontal-dark.svg` | Logo principal, fonds sombres |
| `panocraft-stacked.svg` / `-dark.svg` | Formats carrés, réseaux sociaux, affiches |
| `panocraft-symbol.svg` | Symbole seul, à partir de 48 px |
| `panocraft-symbol-small.svg` | Symbole seul, de 16 à 32 px (joints élargis) |
| `panocraft-symbol-reversed.svg` | Symbole blanc sur fond sombre (joints légèrement élargis) |
| `panocraft-wordmark.svg` | Nom seul, quand le symbole est déjà présent à côté |
| `panocraft-app-icon.svg` / `-small.svg` | Icône d'application (tuile encre, symbole ambre) |

Les variantes une couleur (noir, blanc, ambre, encre) sont dans `variants/`. Le jeu d'icônes web (favicon, icônes 192/512, manifeste) est dans `web/`. Le `.ico` Windows et les PNG d'icône sont dans `icons/`.

## 2. Zone de protection
Autour du logo, laisser un espace vide égal à **une largeur de colonne du symbole** (environ un tiers de sa largeur), sur tous les côtés. Cet espace suit la taille du logo.

## 3. Tailles minimales

| Version | Écran | Impression |
|---|---|---|
| Logo horizontal | 120 px de large | 30 mm |
| Logo empilé | 64 px de large | 18 mm |
| Symbole | 16 px (fichier `-small` jusqu'à 32 px) | 5 mm |

## 4. Couleurs

| Nom | HEX | RGB | CMJN (≈) | Pantone (≈, à vérifier sur nuancier) | Rôle |
|---|---|---|---|---|---|
| **Ambre** | `#F59E2C` | 245 158 44 | 0 37 82 4 | 1375 C | Symbole |
| **Encre** | `#121316` | 18 19 22 | 18 14 0 91 | Black 6 C | Nom, tuile d'icône, fonds sombres |
| **Brume** | `#E5E5EA` | 229 229 234 | 2 2 0 8 | Cool Gray 1 C | Nom sur fond sombre |

**Contrastes mesurés :**
- Ambre sur encre : 8,7 : 1. C'est le meilleur couple : icône, application, fonds sombres.
- Encre sur blanc : 18,6 : 1, pour le nom sur fond clair.
- Ambre sur blanc : 2,1 : 1. Correct pour le symbole, qui n'est pas du texte, mais **jamais de texte ambre sur fond blanc**.

**Couples logo / fond autorisés :**
- symbole ambre + nom encre sur fond clair ;
- symbole ambre + nom brume sur fond encre ou sombre ;
- logo entièrement blanc sur photo, si la zone est calme ;
- logo entièrement noir pour l'impression en une couleur.

Dans l'interface de l'application, l'ambre est disponible sous le nom `--brand`. Il est réservé au logo. L'accent bleu de l'interface (`--primary`) reste celui des boutons.

## 5. Typographie
- **Nom :** Inter Display SemiBold, approche −1,2 %, crénage d'origine. Il est vectorisé dans les fichiers : ne jamais le retaper.
- **Textes autour :** Inter, ou la police système (Segoe UI dans l'application).
- **Licence :** Inter est distribuée sous SIL Open Font License, l'usage dans un logo est autorisé.

## 6. À ne pas faire
- Ne pas déformer, étirer ou faire pivoter le logo.
- Ne pas déplacer les images du symbole ni changer leur décalage : il porte l'idée du balayage.
- Ne pas remplir les joints, surtout l'horizon.
- Ne pas changer les couleurs hors de la palette.
- Ne pas ajouter d'ombre, de contour ou de dégradé.
- Ne pas réarranger le symbole et le nom, ni changer leurs proportions.
- Ne pas poser le logo sur un fond chargé sans la tuile d'icône.

## 7. Notes de livraison
- Les fichiers maîtres sont des SVG sans texte ni effet. Ils sont générés de façon reproductible, avec des coordonnées exactes.
- **Tests passés :**
  - audit SVG à 99–100/100 ;
  - lecture à 16, 24, 32 et 48 px sur fond clair et sombre ;
  - une couleur, inversé, flou, miroir.
- **Marque déposée :** la disponibilité n'est pas vérifiée. Faire une recherche (INPI, EUIPO, recherche d'image inversée) avant tout dépôt ou usage commercial.
- **Fichiers d'impression :** aucun PDF ni EPS fourni. Les produire depuis les SVG avec un logiciel vectoriel si besoin.
