# Gestes de luminosité en lecture et dans les listes de l'accueil

Date : 2026-12-02. Point de départ : `docs/plans/2026-12-02-brightness-gestures-handoff.md`.

## Pourquoi

Régler la lumière pendant la lecture sans ouvrir de menu, comme dans KOReader, que Gabriel utilisait
avant. Aujourd'hui, il faut afficher les barres, toucher l'icône de lumière et manipuler les curseurs
de la fenêtre `FrontlightWindow`. Le geste en L sud-ouest, lui, ne bascule jamais la lumière sur les
Libra, qui ont plusieurs préréglages.

## Objectifs

- **Tap dans le coin bas-gauche** : allume ou éteint la lumière.
- **Glissé vertical sur le bord gauche** : règle l'intensité, vers le haut = plus fort.
- **Glissé vertical sur le bord droit** : règle la chaleur, vers le haut = plus chaud.
- Les deux glissés de bord marchent dans le lecteur et dans les listes de l'accueil (bibliothèque) ;
  le tap dans le coin, seulement dans le lecteur.
- Le pas suit le fonctionnement de KOReader : un glissé court change d'un cran, un glissé long change
  de beaucoup plus.
- Au moment où l'on lève le doigt, une notification donne le nouveau niveau, toujours au même endroit
  en haut de l'écran. Elle remplace la précédente au lieu de s'empiler.
- Le même binaire marche sur la Libra H₂O (modèle 384) et la Libra Colour (modèle 390).

## Non-objectifs

- Suivre le doigt en direct pendant le glissé : le réglage se fait une seule fois, au relevé, comme
  dans KOReader.
- De nouveaux réglages dans `Settings.toml` pour les zones, les pas ou les actions.
- Les gestes de luminosité ailleurs que dans le lecteur et la liste de livres de l'accueil (menus,
  barres de l'accueil, dictionnaire, calculatrice…). La table des matières s'ouvre dans un lecteur
  éphémère : les glissés de bord y règlent aussi la lumière, et le tap bas-gauche la quitte, comme
  aujourd'hui.
- Le tap bas-gauche sur l'accueil : il ouvre toujours le livre ou le dossier touché.
- Corriger le geste en L sud-ouest (`GestureEvent::Corner`), qui reste tel quel.
- Les préréglages de lumière et le capteur de lumière.

## Anti-objectifs

- Quitter le livre par erreur : un glissé de bord un peu en diagonale ne doit pas déclencher le
  `SlantedSwipe` sud-ouest.
- Perdre le tap qui tourne la page, ou le glissé horizontal qui tourne la page en partant d'un bord.
- Un écran rempli de notifications après plusieurs réglages successifs.
- Éteindre la lumière en glissant : l'extinction se fait seulement par le tap dans le coin.

## Ce que fait KOReader (lu dans son code)

`frontend/device/devicelistener.lua` (`calculateGestureDelta`, `onChangeFlIntensity`,
`onChangeFlWarmth`), `plugins/gestures.koplugin/defaults.lua`, `defaults.lua`,
`frontend/ui/widget/notification.lua`, branche `master` lue le 2026-12-02.

- **Gestes par défaut** : bord gauche vers le haut/bas = `increase_frontlight` / `decrease_frontlight`,
  bord droit vers le haut/bas = chaleur. Les bords sont les huitièmes gauche et droit de l'écran
  (`DSWIPE_ZONE_LEFT_EDGE = {x = 0, w = 1/8}`), sur toute la hauteur.
- **Pas** : le réglage se fait une fois, au relevé.
  `x = min(1, distance / (0,8 × hauteur de l'écran))`, puis `delta = ceil(max / 2 × x²)`. Un glissé
  court donne donc toujours au moins 1 ; un glissé de 80 % de la hauteur ou plus donne la moitié de la
  plage d'un coup.
- **Unités** : sur Kobo, l'intensité va de 0 à 100 (`fl_max = 100`), soit la valeur écrite telle
  quelle dans `/sys/class/backlight/mxc_msp430.0/brightness`. Un cran d'intensité vaut donc 1 point
  sur 100. La chaleur, elle, se calcule dans l'échelle native du matériel : 0 à 10 sur les deux Libra
  (`nl_max = 10`, `Kobo_storm` comme `Kobo_monza`). Un cran de chaleur vaut 1 sur 10, et un glissé
  ajoute au plus 5.
- **Bornes** : KOReader éteint la lumière quand l'intensité arrive à 0 ; il borne la chaleur entre 0
  et la valeur maximale. Partir d'une lumière éteinte revient à partir de 0.
- **Notification** : un « toast » en haut de l'écran, au centre, fermé au bout de 2 s **ou au geste
  suivant**. C'est cette fermeture au geste suivant qui le fait réapparaître toujours au même endroit,
  au lieu de s'empiler sous le précédent.

## Approches considérées

- **Réglage au relevé, pas de KOReader** (choisie par Gabriel) : on réutilise les gestes que Plato
  reconnaît déjà au relevé (`Swipe`, `SlantedSwipe`). Pas de nouvelle mécanique de suivi du doigt.
  Contrepartie : on règle « par essais », la notification aidant.
- **Suivi en direct** (proposé d'abord, écarté par Gabriel) : il faudrait lire dans le lecteur les
  événements bruts du doigt (`DeviceEvent::Finger`) et écrire dans le sysfs à chaque mouvement. Plus
  de code et un comportement différent de celui que Gabriel connaît.
- **Petite zone carrée pour le tap lumière, le reste du triangle gardant la table des matières**
  (écarté) : deux cibles collées provoquent des taps ratés.

## Conception

### Tap dans le coin bas-gauche

Le triangle `Region::Corner(DiagDir::SouthWest)` de `Region::from_point` (`geom.rs`) ne change pas :
réglages par défaut `corner-width = 0.4`, soit des côtés d'environ 252 px (≈ 21 mm) sur les deux
Libra. Dans `GestureEvent::Tap` (`view/reader/mod.rs`, branche `DiagDir::SouthWest` hors zoom
`Custom`) :

- **Lecture normale** (ni recherche, ni livre éphémère) : envoie `Event::ToggleFrontlight` au lieu
  d'ouvrir la table des matières. La table des matières reste accessible par l'icône de la barre
  d'outils et le libellé du chapitre, une fois les barres affichées.
- **Pendant une recherche** : inchangé, page de résultats précédente.
- **Livre éphémère** : inchangé, on quitte le livre.
- **Zoom `Custom`** : inchangé, défilement en diagonale.

`Event::ToggleFrontlight` est déjà traité par `app.rs` (`context.set_frontlight`), qui met aussi à jour
l'icône de la barre du haut. Pas de notification pour le tap : la lumière qui s'allume ou s'éteint
suffit (mon choix, Gabriel n'a demandé la notification que pour le niveau).

### Bandes de bord

Deux bandes verticales sur toute la hauteur de la vue (`self.rect` du lecteur ou de l'accueil, qui
occupent tous deux l'écran entier) :

- bande gauche : `x < rect.min.x + L` ;
- bande droite : `x >= rect.max.x - L` ;
- `L = mm_to_px(12 mm)` (141 px à 300 ppi), la même valeur sur les deux Libra, qui ont le même
  écran (1264×1680, 300 ppi).

Les bandes suivent l'orientation affichée : en paysage, ce sont les bords gauche et droit de l'écran
tel qu'on le tient.

### Quel geste règle la lumière

Dans `Reader::handle_event` et `Home::handle_event`, avant leurs branches de gestes actuelles, un
glissé d'un doigt devient un réglage de lumière quand les trois conditions sont réunies (et celles
propres à chaque vue, plus bas) :

1. le geste est un trait d'un doigt : `GestureEvent::Swipe`, `SlantedSwipe`, `Arrow` ou `Corner` ;
2. son point de départ `start` est dans une des deux bandes ;
3. il est surtout vertical d'un bout à l'autre : `|end.y - start.y| > |end.x - start.x|`.

`Arrow` et `Corner` sont inclus parce qu'un glissé du pouce le long du bord est souvent courbé : si le
trait s'écarte de la droite entre ses extrémités de plus d'un cinquième de sa longueur,
`interpret_segment` (`gesture.rs`) en fait un `Arrow` ou un `Corner`, dont la direction est celle du
coude, ici horizontale. Un glissé de lumière courbé ouvrirait alors le chapitre précédent ou suivant
(`Arrow` ouest/est). Le pas se calcule de la même façon, sur `|end.y - start.y|`.

**Dans le lecteur**, seulement quand il n'affiche que la page (et d'éventuelles notifications) :
barres, clavier de recherche, menus ou recadrage des marges affichés, le geste garde son comportement
actuel. Sinon le même glissé serait mangé par une barre s'il est droit, mais réglerait la lumière
s'il est courbé. (Gabriel a demandé que ça marche aussi dans l'accueil ; rien ne change pour le
lecteur avec les barres affichées.)

**Dans l'accueil**, seulement quand le trait **part et finit** dans la liste de livres (la vue `Shelf`,
`self.children[self.shelf_index]`), et qu'aucune vue posée au-dessus de la liste (enfant d'indice
supérieur à `shelf_index` : clavier, barre de recherche remontée sur la liste, notification) ne
contient son départ ou son arrivée. Les barres de l'accueil (barre du haut, barre de navigation,
barre d'adresse, barre du bas) sont toujours affichées et gardent leurs gestes : un trait qui part
d'elles ou qui y finit ne règle pas la lumière. Sans cette règle, le même trait serait pris par une
barre ou le clavier s'il est droit (ils ne prennent que les `Swipe` droits), mais réglerait la lumière
s'il est courbé. Les menus et fenêtres posés sur l'accueil (`Menu`, `Dialog`, `FrontlightWindow`)
prennent déjà tous les gestes avant l'accueil.

Conséquence : le plus long glissé possible dans la liste fait environ 75 % de la hauteur d'écran au
lieu de 80 % : le plus grand pas d'intensité d'un seul glissé y est d'environ 44 au lieu de 50. À
juger sur la liseuse.

Ce que ça coûte dans l'accueil, en partant d'une bande dans la liste et en glissant surtout
verticalement sans en sortir :

- les gestes en `<` et `>` (`Arrow` ouest/est : première/dernière page de la liste) et en L
  (`Corner` : livre précédent/suivant ayant changé de statut) ne font plus leur action ;
- les `Arrow` nord/sud (dossier racine, barre de recherche), surtout horizontaux, sont intacts, comme
  le tap sur un livre de la bande et le glissé horizontal qui change de page de la liste.

Le geste est alors consommé : ni tour de page, ni défilement, ni changement de chapitre, ni sortie du
livre, ni rotation. Les autres gestes ne changent pas :

- un glissé surtout horizontal qui part d'une bande tourne la page (de livre ou de liste), comme
  aujourd'hui ;
- un tap dans une bande garde son effet actuel (bande ouest : page précédente ; bande est : page
  suivante ; coins : leurs actions) ;
- les gestes à deux doigts ne sont pas concernés.

Limite connue, acceptée : si le doigt reste immobile environ 666 ms avant de glisser, `gesture.rs`
envoie `HoldFingerShort` et abandonne le trait ; le lecteur traite alors un appui long (sélection,
définition), pas un réglage de lumière. La corriger demanderait de modifier `gesture.rs`.

Ce que ça coûte, accepté par Gabriel :

- **Bord gauche** : en `FitToWidth` et en zoom `Custom` (PDF), un glissé vertical qui part de la bande
  ne fait plus défiler. Un glissé en diagonale qui part de la bande gauche vers le bas, surtout
  vertical, ne quitte plus le livre (c'est voulu).
- **Bord droit** : même perte de défilement vertical en `FitToWidth` et `Custom`. Un `SlantedSwipe`
  surtout vertical qui part de la bande droite ne fait plus de rotation (nord-ouest/sud-est) ni
  d'inversion des couleurs (nord-est). Le tap dans la bande droite (page suivante) et le glissé vers
  la gauche qui en part (page suivante) restent intacts.
- **Les deux bords** : un geste en `<` ou `>` (`Arrow` ouest/est, chapitre précédent/suivant) ou en L
  (`Corner`, signets, chaleur/inversion) qui part d'une bande et qui est surtout vertical d'un bout à
  l'autre règle la lumière au lieu de son action. Tracés ailleurs, ces gestes ne changent pas. Les
  `Arrow` nord/sud (recherche, en `^` ou `v`) sont surtout horizontaux d'un bout à l'autre : intacts.
- En `FitToPage` (cas des EPUB), les glissés verticaux ne faisaient rien : rien n'est perdu.

### Calcul du pas

Une fonction pure, testable, transpose `calculateGestureDelta` :

```
pas(distance, hauteur, max) = ceil(max / 2 × x²), avec x = min(1, distance / (0,8 × hauteur))
```

- `distance` = `|end.y - start.y|`, la composante verticale du glissé (KOReader prend la longueur du
  geste ; pour un geste surtout vertical, la différence est faible ; mon choix, pour que la partie
  horizontale d'un geste en biais ne compte pas).
- `hauteur` = hauteur de la vue, lecteur ou accueil (`self.rect.height()`, l’écran entier).
- Le sens : vers le haut (`end.y < start.y`) = +, vers le bas = −.
- Toute distance qui a produit un glissé (au-delà du `TAP_JITTER_MM` de 6 mm) donne au moins 1.

Exemples sur la Libra en portrait (hauteur 1680 px, 0,8 × hauteur = 1344 px) :

| Glissé | x | Pas d'intensité (max 100) | Pas de chaleur (max 10) |
|---|---|---|---|
| 1 cm ≈ 118 px | 0,09 | 1 | 1 |
| 3 cm ≈ 354 px | 0,26 | 4 | 1 |
| 6 cm ≈ 709 px | 0,53 | 14 | 2 |
| 1344 px ou plus | 1 | 50 | 5 |

### Intensité (bord gauche)

L'intensité de Plato est un `f32` entre 0 et 100 (`context.frontlight`), écrit arrondi dans le sysfs.
On travaille en entiers :

- **Lumière allumée** (`context.settings.frontlight`) : `nouvelle = clamp(round(actuelle) ± pas, 1,
  100)`, puis `context.frontlight.set_intensity(nouvelle)`. La descente s'arrête à 1 : on n'éteint pas
  en glissant (accord de Gabriel, Q4).
- **Lumière éteinte, glissé vers le haut** : allume la lumière à l'intensité `clamp(pas, 1, 100)`,
  comme si l'on partait de 0, avec la chaleur enregistrée : on écrit d'abord cette intensité dans
  `settings.frontlight_levels`, puis `context.set_frontlight(true)`, pour une seule écriture
  d'intensité (pas de flash à l'ancien niveau). Dans le lecteur, les barres n'étant pas affichées
  (voir plus haut), aucune icône n'est à mettre à jour ; dans l'accueil, la barre du haut est
  toujours là et son icône de lumière est mise à jour comme pour `Event::ToggleFrontlight`.
- **Lumière éteinte, glissé vers le bas** : ne change rien ; la notification dit « Lumière éteinte ».

L'intensité choisie est enregistrée comme aujourd'hui : `context.frontlight.levels()` est recopié dans
`settings.frontlight_levels` à l'extinction, à la mise en veille et à la fermeture de Plato. Pas de
changement à ce
mécanisme.

### Chaleur (bord droit)

La chaleur de Plato va de 0 à 100 et `PremixedFrontlight::set_warmth` écrit `round(chaleur / 10)`
(inversé sur les deux Libra, mark ≠ 8). On calcule dans l'échelle native 0–10, comme KOReader, pour
que chaque glissé change vraiment quelque chose :

- **Lumière allumée** : `native = clamp(round(chaleur / 10) ± pas, 0, 10)`, puis
  `context.frontlight.set_warmth(native × 10)`.
- **Lumière éteinte** : ne change rien ; la notification dit « Lumière éteinte ». (Mon choix : changer
  la chaleur d'une lumière éteinte demanderait de modifier aussi `settings.frontlight_levels`, que
  `set_frontlight(true)` remet en place ; peu utile, et invisible.)

Les deux Libra ont une lumière `FrontlightKind::Premixed`, dont la chaleur a 11 crans (0 à 10). Le
bord droit ne règle la chaleur que sur ce type de lumière ; ailleurs (lumière `Standard` sans chaleur,
ou `Natural` à chaleur continue, aucun des deux chez Gabriel), il laisse passer le geste comme
aujourd'hui.

### Notification

Le texte, en français comme le reste de l'interface de reader-kobo :

- intensité : « Lumière : 42 » (sur 100, sans « % », comme KOReader) ;
- chaleur : « Chaleur : 3 » (échelle native 0–10, comme KOReader) ;
- lumière éteinte : « Lumière éteinte ».

Placement et remplacement :

- Toujours au même endroit : centrée horizontalement, en haut de l'écran, sous la hauteur de la barre
  du haut (la même hauteur `dy` que la première place de `Notification::new`). Elle n'utilise pas la
  rotation des six places de `context.notification_index`.
- Une seule à la fois : si une notification de lumière est déjà affichée, elle est retirée (sa zone
  est redessinée) avant d'afficher la nouvelle. Elle reste centrée en haut après une rotation (l'accueil
  redimensionne ses notifications ; le lecteur, non). Quand un livre s'ouvre depuis l'accueil, une
  notification de lumière encore affichée sur l'accueil est retirée, pour ne pas la retrouver figée au
  retour, posée sur la première rangée de livres. La minuterie de fermeture d'une ancienne notification
  ne doit pas fermer la nouvelle.
- Elle se ferme seule après le délai des notifications de Plato (4 s, `NOTIFICATION_CLOSE_DELAY`).

Comment l'obtenir dans le code est laissé au constructeur, avec une préférence pour étendre
`Notification` (par exemple un constructeur à place fixe et une variante de `ViewId` dédiée) plutôt
qu'une nouvelle vue.

### Observabilité

Une ligne dans `info.log` à chaque réglage par geste, au format des journaux existants : quel bord,
sens, distance, pas, valeur avant et après (ou « lumière éteinte, ignoré »). C'est ce qui permettra de
retoucher le pas ou la largeur des bandes après quelques jours d'usage.

## Contraintes

- Rien n'est écrit sur une liseuse sans le feu vert de Gabriel ; vérifier le modèle (`.kobo/version`)
  avant chaque écriture, les deux peuvent être montées en même temps.
- Rester proche d'upstream : modifications localisées dans `view/reader/mod.rs`, `view/home/mod.rs`,
  `view/notification.rs` (et `view/mod.rs` pour un `ViewId`), plus un module partagé par le lecteur
  et l'accueil ; pas de réécriture de `gesture.rs`.
- Test sur appareil : la lumière n'a pas encore été vérifiée sur la Libra Colour ; KOReader utilise
  pour `Kobo_monza` les mêmes fichiers sysfs que Plato (`mxc_msp430.0/brightness`,
  `lm3630a_led/color`, chaleur inversée).

## Ce qui reste au constructeur

- La forme exacte de la notification à place fixe et de son remplacement.
- Le découpage du code partagé entre le lecteur et l'accueil (classement du geste, pas, application
  aux niveaux, notification), du moment que la logique de décision est pure et testée.
- La structure des tests (fonction de pas, classement des gestes dans les bandes).

## Vérification attendue

- Tests unitaires : fonction de pas (bornes, exemples du tableau), classement d'un geste (bande
  gauche/droite, vertical/horizontal, `Swipe`/`SlantedSwipe`/`Arrow`/`Corner`).
- Sur la Libra H₂O puis sur la Libra Colour, avec le feu vert de Gabriel : tap coin bas-gauche
  (allume/éteint), glissés courts et longs sur chaque bord, glissé vers le haut lumière éteinte,
  glissé horizontal qui part d'un bord (la page tourne), taps dans les bandes (la page tourne),
  glissé du pouce volontairement courbé le long d'un bord (la lumière change, pas le chapitre),
  plusieurs glissés de suite (une seule notification, toujours au même endroit), sens de la chaleur
  (vers le haut = plus chaud), en portrait et en paysage. Dans l'accueil : glissés de bord sur la
  liste (intensité, chaleur, icône de la barre du haut quand la lumière s'allume), glissé horizontal
  sur la liste (la page de la liste change), tap sur un livre dans une bande (il s'ouvre), glissé
  depuis la barre du haut ou du bas (comportement actuel).
