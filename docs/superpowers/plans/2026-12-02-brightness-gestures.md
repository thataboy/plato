# Gestes de luminosité — plan d'implémentation

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal :** dans le lecteur, un tap dans le coin bas-gauche allume ou éteint la lumière ; un glissé
vertical sur le bord gauche règle l'intensité et sur le bord droit la chaleur, avec le pas de
KOReader et une notification à place fixe.

**Architecture :** un module pur `view/reader/light_gesture.rs` décide si un geste est un réglage de
lumière, calcule le pas et les nouveaux niveaux (testé unitairement). `Reader::handle_event` l'appelle
avant ses branches de glissé et applique le résultat à `context.frontlight`. `Notification` gagne
un constructeur à place fixe pour la notification de lumière, que le lecteur remplace à chaque réglage.

**Tech Stack :** Rust, crate `plato-core` (fork de Plato).

**Spec :** `docs/superpowers/specs/2026-12-02-brightness-gestures-design.md`

## Global Constraints

- Bande de bord : `L = mm_to_px(12.0, CURRENT_DEVICE.dpi)`, sur toute la hauteur de `self.rect`.
- Pas : `ceil(max / 2 × x²)`, `x = min(1, distance / (0,8 × hauteur))`, `distance = |end.y - start.y|`,
  `hauteur = self.rect.height()`. Intensité : `max = 100`, bornes 1..100. Chaleur : `max = 10`
  (crans natifs), bornes 0..10, écrite `native × 10`.
- Chaleur seulement si `CURRENT_DEVICE.frontlight_kind() == FrontlightKind::Premixed`.
- Textes : « Lumière : N », « Chaleur : N », « Lumière éteinte ».
- Pas de nouveau réglage dans `Settings.toml`. Pas de modification de `gesture.rs` ni de `geom.rs`.
- Commentaires : seulement ce que le code ne dit pas. Pas de `CHANGELOG.md` dans ce repo.
- Vérifications : `cargo test -p plato-core` et `cargo check -p plato -p emulator`, sans nouvel
  avertissement.
- Rien n'est écrit sur une liseuse sans le feu vert de Gabriel ; vérifier `.kobo/version` (modèle 384
  ou 390) avant chaque écriture.

## Review Focus

- Glissé courbé le long d'un bord (`Arrow`/`Corner`) : doit régler la lumière, pas changer de
  chapitre — test dans la tâche 1.
- Glissé horizontal qui part d'une bande : doit tourner la page — test dans la tâche 1 (`None`).
- Glissé vers le bas lumière éteinte : ne doit rien allumer — test dans la tâche 1.
- Plusieurs réglages en moins de 4 s : une seule notification, la minuterie d'une ancienne ne ferme
  pas la nouvelle — test `light_notif_ids_differ` dans la tâche 3, puis vérifié dans l'émulateur
  (tâche 4) et sur la liseuse (tâche 5).
- Barres, clavier de recherche ou recadrage des marges affichés : un glissé de bord ne règle pas la
  lumière, il garde son comportement actuel — garde de la tâche 4, vérifiée dans l'émulateur.
- Intensité stockée non entière (ex. 42,6 venant des curseurs) : arrondie avant d'ajouter le pas —
  test dans la tâche 1.

---

### Tâche 1 : module pur `light_gesture`

**Files :**
- Create : `crates/core/src/view/reader/light_gesture.rs` (code et `mod tests`)
- Modify : `crates/core/src/view/reader/mod.rs:1-9` (`mod light_gesture;`)

**Interfaces :**
- Produces :
  - `pub enum Edge { Left, Right }` (`Debug, Copy, Clone, PartialEq, Eq`)
  - `pub fn edge_swipe(gesture: &GestureEvent, rect: Rectangle, band: i32) -> Option<(Edge, i32)>` :
    `Some((bord, dy_vers_le_haut))` pour un `Swipe`, `SlantedSwipe`, `Arrow` ou `Corner` dont `start`
    est dans une bande (`start.x < rect.min.x + band` ou `start.x >= rect.max.x - band`, et
    `rect.includes(start)`) et `|dy| > |dx|` ; `dy_vers_le_haut = start.y - end.y`. Sinon `None`.
  - `pub fn step(distance: i32, height: i32, max: i32) -> i32`
  - `pub fn next_intensity(current: f32, on: bool, up: i32, height: i32) -> Option<f32>` : `up` est la
    distance verticale signée (positive = vers le haut), le pas vaut `step(|up|, height, 100)`.
    `None` = lumière éteinte et glissé vers le bas (rien à faire).
  - `pub fn next_warmth(current: f32, up: i32, height: i32) -> f32` : pas `step(|up|, height, 10)` en
    crans natifs ; retourne la valeur Plato (0..100, multiple de 10).

- [ ] **Step 1 : écrire les tests** (`mod tests` dans `light_gesture.rs`), rect = `rect![0, 0, 1264, 1680]`, band = 141 :
  - `edge_swipe` : `Swipe` de (20, 1000) à (30, 600) → `Some((Left, 400))` ; de (1250, 600) à
    (1240, 1000) → `Some((Right, -400))` ; `Swipe` de (20, 800) à (600, 820) → `None` ; départ
    (300, 1000) → `None` ; `SlantedSwipe` de (20, 600) à (300, 1000) → `Some((Left, -400))` ;
    `Arrow { dir: Dir::East, start: (20, 1000), end: (25, 600) }` → `Some((Left, 400))` ;
    `Corner` de (1250, 1000) à (1200, 600) → `Some((Right, 400))` ; `Tap((20, 1000))` → `None` ;
    `MultiSwipe` → `None`.
  - `step` avec hauteur 1680 : distances 118, 354, 709, 1344, 2000 → 1, 4, 14, 50, 50 pour `max = 100` ;
    → 1, 1, 2, 5, 5 pour `max = 10` ; distance 1 → 1.
  - `next_intensity`, hauteur 1680 : `(42.0, true, 354)` → `Some(46.0)` ; `(42.6, true, 118)` →
    `Some(44.0)` ; `(3.0, true, -709)` → `Some(1.0)` ; `(95.0, true, 709)` → `Some(100.0)` ;
    `(0.0, false, 354)` → `Some(4.0)` ; `(50.0, false, -354)` → `None`.
  - `next_warmth`, hauteur 1680 : `(30.0, 354)` → `40.0` ; `(34.0, -709)` → `10.0` ; `(90.0, 1344)` →
    `100.0` ; `(10.0, -1344)` → `0.0`.
- [ ] **Step 2 : lancer** `cargo test -p plato-core light_gesture` — FAIL (module absent).
- [ ] **Step 3 : implémenter** les quatre fonctions. `step` : `((max as f32 / 2.0) * x * x).ceil() as i32`
  avec `x = (distance as f32 / (0.8 * height as f32)).min(1.0)`, puis `.max(1)`. Intensité éteinte et
  `up > 0` : part de 0. Chaleur : `native = (current / 10.0).round() as i32`.
- [ ] **Step 4 : lancer** `cargo test -p plato-core light_gesture` — PASS.
- [ ] **Step 5 : commit** `git commit -m "Light gesture classification and KOReader-style steps"`

### Tâche 2 : tap dans le coin bas-gauche

**Files :**
- Modify : `crates/core/src/view/reader/mod.rs`, `GestureEvent::Tap`, branche
  `Region::Corner(DiagDir::SouthWest)` hors zoom `Custom` (vers la ligne 4172).

- [ ] **Step 1 : remplacer** `hub.send(Event::Show(ViewId::TableOfContents))` par
  `hub.send(Event::ToggleFrontlight)` dans le seul cas « ni recherche, ni éphémère ». Les cas recherche,
  éphémère et zoom `Custom` restent tels quels.
- [ ] **Step 2 : lancer** `cargo check -p plato -p emulator` — OK, sans nouvel avertissement (l'import de
  `ViewId::TableOfContents` reste utilisé ailleurs dans le fichier).
- [ ] **Step 3 : commit** `git commit -m "Bottom-left corner tap toggles the frontlight in the reader"`

Pas de test unitaire : `Reader` ne se construit pas sans document ; vérifié sur la liseuse (tâche 5).

### Tâche 3 : notification de lumière à place fixe

**Files :**
- Modify : `crates/core/src/view/mod.rs:541` (variante `ViewId::LightNotif(Id)`)
- Modify : `crates/core/src/view/notification.rs` (constructeur, placement, tests)

**Interfaces :**
- Produces :
  - `Notification::new_light(text: String, hub: &Hub, rq: &mut RenderQueue, context: &mut Context) -> Notification` :
    `view_id = ViewId::LightNotif(id)` (id neuf à chaque fois, la minuterie de l'ancienne ferme donc
    l'ancienne seulement), centrée horizontalement, `dy = small_height + padding` comme la place 0 de
    `new`, sans toucher `context.notification_index`.
  - `fn light_rect(text_width: i32, padding: i32, x_height: i32, screen_width: i32, small_height: i32) -> Rectangle`
    (privée, pure) : le rectangle centré, utilisé par `new_light`.
  - Pas de méthode `is_light` : le lecteur reconnaît une notification de lumière à son
    `view_id()` (`Some(ViewId::LightNotif(_))`).
  - `resize` n'est pas modifié : les notifications ne sont pas redimensionnées par le lecteur
    (`Reader::resize` ne touche pas ses enfants) ; après une rotation, elle reste au plus 4 s à son
    ancienne place, comme les autres.

- [ ] **Step 1 : écrire le test** `light_rect_is_centered_below_top_bar` : `light_rect(300, 30, 20, 1264, 60)` →
  largeur `300 + 3 × 30`, hauteur `7 × 20`, `min.x == (1264 - 390) / 2`, `min.y == 60 + 30`.
  Et `light_notif_ids_differ` : deux `ViewId::LightNotif(ID_FEEDER.next())` successifs sont différents
  (c'est ce qui empêche la minuterie de l'ancienne de fermer la nouvelle via `Event::Close(id)`).
- [ ] **Step 2 : lancer** `cargo test -p plato-core notification` — FAIL.
- [ ] **Step 3 : implémenter** `light_rect` et `new_light` (le calcul existant de `new` reste tel quel).
- [ ] **Step 4 : lancer** `cargo test -p plato-core notification` — PASS.
- [ ] **Step 5 : commit** `git commit -m "Fixed-position light notification"`

### Tâche 4 : brancher les glissés de bord dans le lecteur

**Files :**
- Modify : `crates/core/src/view/reader/mod.rs` : nouvelle branche en tête des gestes de
  `Reader::handle_event` (avant `GestureEvent::Swipe`, vers la ligne 3639), méthodes privées
  `adjust_light` et `show_light_notif`.

**Interfaces :**
- Consumes : `light_gesture::{edge_swipe, next_intensity, next_warmth, Edge}` (tâche 1),
  `Notification::new_light`, `ViewId::LightNotif` (tâche 3).

- [ ] **Step 1 : interception** au début de `handle_event`, avant le `match *evt`, en `if let`
  imbriqués (crate en édition 2021 : ni gardes `if let` de `match`, ni `let` chaînés) :
  `if let Event::Gesture(ref ge) = *evt`, puis `if let Some((edge, up)) = edge_swipe(ge, self.rect, band)`,
  alors `self.adjust_light(edge, up, hub, rq, context)` et `return true`. Conditions :
  - seulement si le lecteur n'a pas d'autre enfant que des notifications (`self.children` ne contient
    que des vues dont `view_id()` est `MessageNotif` ou `LightNotif`). En lecture simple, le lecteur
    n'a aucun enfant (`children: Vec::new()` à la construction) ; barres, clavier, menus et recadrage
    des marges en ajoutent, et le geste garde alors son comportement actuel ;
  - `Edge::Right` hors `FrontlightKind::Premixed` : ne pas consommer, laisser le geste aux branches
    existantes ;
  - `band = mm_to_px(12.0, CURRENT_DEVICE.dpi) as i32` (141 px à 300 ppi), `h = self.rect.height() as i32`.
- [ ] **Step 2 : `adjust_light`** :
  - `Left` : `next_intensity(context.frontlight.levels().intensity, context.settings.frontlight, up, h)`.
    `None` → notification « Lumière éteinte ». Si la lumière était éteinte et `Some(v)` :
    `context.settings.frontlight_levels.intensity = v` puis `context.set_frontlight(true)` (une seule
    écriture d'intensité, pas de flash à l'ancien niveau). Sinon `context.frontlight.set_intensity(v)`.
    Notification « Lumière : {v} ».
  - `Right` : lumière éteinte → « Lumière éteinte » ; sinon `set_warmth(next_warmth(...))`,
    notification « Chaleur : {native} ».
  - Une ligne `eprintln!` (vers `info.log`) : `light gesture: edge={:?} up={} step={} {before} -> {after}`
    ou `... ignored (light off)` ; le pas affiché est recalculé avec `step(up.abs(), h, 100 ou 10)`.
- [ ] **Step 3 : `show_light_notif(text)`** : retire l'enfant dont `view_id()` est `Some(ViewId::LightNotif(_))`,
  s'il existe (`rq.add(RenderData::expose(rect, UpdateMode::Gui))` sur son rectangle), puis pousse
  `Notification::new_light(text, ...)` dans `self.children`.
- [ ] **Step 4 : lancer** `cargo test -p plato-core` et `cargo check -p plato -p emulator` — PASS, sans
  nouvel avertissement.
- [ ] **Step 5 : essai dans l'émulateur** (`PRODUCT=storm MODEL_NUMBER=384 cargo run -p emulator`,
  pour avoir l'écran 1264×1680 à 300 ppi et une lumière `Premixed` ; sans ces variables, l'émulateur
  simule une Touch sans chaleur et le bord droit ne fait rien), un EPUB : glissés sur chaque bord à
  la souris, plusieurs de suite en moins de 4 s (une seule notification, centrée en haut), glissé
  horizontal depuis un bord (la page tourne), barres affichées (le glissé de bord ne règle pas la
  lumière). L'émulateur n'a pas de vraie lumière : seule la logique et l'affichage s'y vérifient.
- [ ] **Step 6 : commit** `git commit -m "Edge swipes adjust frontlight intensity and warmth in the reader"`

### Tâche 5 : essai sur les deux liseuses

Seulement avec le feu vert de Gabriel, relayé par le chef. Avant toute copie, lire `.kobo/version` du
volume monté : modèle 384 = Libra H₂O, 390 = Libra Colour. Garder le binaire précédent le temps de
l'essai seulement.

- [ ] **Step 1 : Libra H₂O**, liste de la spec (« Vérification attendue »), portrait puis paysage ; relever
  les lignes `light gesture:` de `info.log`.
- [ ] **Step 2 : Libra Colour**, même liste ; vérifier en plus que la lumière répond (jamais testée sur ce
  modèle) et que vers le haut = plus chaud.
- [ ] **Step 3 : rapport** : ce qui a été vérifié sur chaque modèle, ce qui ne l'a pas été, réglages du pas
  ou de la bande à revoir.
