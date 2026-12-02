# Gestes de luminosité — handoff de conception

Point de départ pour la session qui concevra les gestes de luminosité en lecture. Rien n'est conçu
ici : ce document dit ce qui est acquis, ce qui reste à trancher et où regarder.

## Objectif

Régler la lumière pendant la lecture sans ouvrir de menu, comme dans KOReader.

## Acquis (accord de Gabriel)

- **Tap dans le coin bas-gauche** : allume ou éteint la lumière.
- **Glissé sur le bord gauche** : règle l'intensité (vertical dans KOReader, supposé ici aussi).

## Question ouverte

Réserver une petite zone en bas à gauche pour le tap lumière, alors qu'un tap à cet endroit tourne
la page aujourd'hui. Il faut décider de la taille et de la forme de la zone, et de ce que perd ou
garde le geste actuel.

État du code (lu le 2026-12-02, à confirmer pendant la conception, sans conclusion) :

- **Zones de tap** : `crates/core/src/view/reader/mod.rs`, `GestureEvent::Tap` (le `match
  Region::from_point` vers la ligne 4144) et `Region::from_point` dans `crates/core/src/geom.rs`.
  `reader.strip-width` (0.6) et `reader.corner-width` (0.4), valeurs par défaut que la Libra H₂O
  garde, sont des fractions de min(largeur, hauteur)/2. Chaque coin est un **triangle** posé
  au-dessus des bandes ; sur la Libra (1264×1680, si la vue est plein écran) ses côtés font
  environ 252 px (≈ 21 mm), la bande ouest environ 379 px de large et la bande sud autant de haut.
  Un tap en bas à gauche hors du triangle tombe donc dans la bande ouest (`reader.west-strip`,
  `"previous-page"` par défaut : la page tourne) ou dans la bande sud (`"toggle-bars"`).
- **Coin `SouthWest` au tap** : table des matières ; quitte le livre en mode éphémère ; page
  précédente pendant une recherche ; défilement en zoom `Custom` (branche vers la ligne 4119).
- **Geste `GestureEvent::Corner`** (vers la ligne 3730) : un trait en L, n'importe où sur l'écran,
  dont le coude donne la direction (`gesture.rs`, vers la ligne 366). Coude sud-ouest : bascule la
  lumière s'il y a au plus un préréglage de lumière, sinon applique le préréglage deviné
  (`guess_frontlight`) quand la lumière est allumée et ne fait rien quand elle est éteinte. La
  Libra a plusieurs `[[frontlight-presets]]` : ce geste n'y bascule donc jamais la lumière.
- **Glissés** (`GestureEvent::Swipe`, vers la ligne 3639) : horizontaux = tourner les pages. En
  `FitToPage` (cas des EPUB), un glissé vertical ne fait rien (`vertical_scroll` sort tout de
  suite) ; il défile en `FitToWidth` et `Custom`. `GestureEvent::SlantedSwipe` sud-ouest (vers la
  ligne 3663) quitte le livre : un glissé de bord imprécis devra s'en distinguer.
- **Lumière** : `Event::ToggleFrontlight` (traité dans `crates/plato/src/app.rs`),
  `context.frontlight`, `crates/core/src/view/frontlight.rs` (le réglage actuel par fenêtre).

## Contexte à lire

- `docs/roadmap.md` : la note sur une réécriture plus idiomatique ; le contrôle de la lumière vit
  en partie dans la boucle d'événements de `crates/plato/src/app.rs`.
- `docs/superpowers/specs/2026-11-29-reader-kobo-design.md` et
  `docs/superpowers/plans/2026-11-29-reader-kobo-first-slice.md` : conception d'ensemble de
  reader-kobo et première tranche.
- `docs/superpowers/specs/2026-12-01-sync-wifi-battery-design.md` et
  `docs/superpowers/plans/2026-12-01-sync-wifi-battery.md` : la sync Wi-Fi (PR #30, #31, #33 et #35,
  livrée et validée sur la Libra H₂O). Cette spec renvoie explicitement les gestes de luminosité à une
  conception séparée : c'est celle-ci.
- Le suivi transverse de l'écosystème (reader-hub, reader-kobo, …) sera dans
  `reader-hub/docs/plans/ecosystem.md`, créé par une autre session.

## Pour la session de conception

- Conception dans une session dédiée, avec Gabriel ; spec puis plan dans `docs/superpowers/`,
  comme les travaux précédents.
- Tester sur la Libra H₂O (branchée en USB, binaire dans `.adds/reader-kobo/`). Les sauvegardes de
  test de la sync (`plato.prev`, `info.log.test*`, …) ont été supprimées le 2026-12-02 : en garder
  de nouvelles seulement le temps d'un essai.
