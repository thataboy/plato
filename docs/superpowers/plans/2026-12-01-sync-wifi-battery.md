# Wi‑Fi et synchro reader-hub — plan d'implémentation

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Une radio pilotée par un seul gestionnaire à trois positions (always / on-demand / off), une
synchro qui tente la requête avant d'allumer la radio, se met en pause hors ligne et montre qu'elle
avance, un indicateur Wi‑Fi dans la barre du haut, et des traces dans `info.log`.

**Architecture:** Phase 1 ne touche que le worker reader-hub (`crates/core/src/reader_hub/`).
Phase 2 ajoute `crates/core/src/wifi.rs`, un automate pur (sans E/S, horloge passée en paramètre)
logé dans `Context` ; `app.rs` (et l'émulateur) exécutent ses actions (scripts, sondage) et tous les
usages du Wi‑Fi passent par lui. Phase 3 ajoute la lecture du signal et un widget dans `TopBar`.

**Tech Stack:** Rust (workspace Plato), serde/toml, `reqwest` bloquant, `std::sync::mpsc`,
`std::thread::scope`, SVG pour les icônes.

**Spec:** `docs/superpowers/specs/2026-12-01-sync-wifi-battery-design.md`

## Global Constraints

- Une PR brouillon par phase, empilées : phase 1 sur la branche `sync-wifi-battery` (base `main`,
  elle porte déjà la conception et ce plan), phase 2 sur `wifi-manager` (base `sync-wifi-battery`),
  phase 3 sur `wifi-indicator` (base `wifi-manager`).
- `Settings.toml` sans mots français : `wifi = "always" | "on-demand" | "off"` (défaut
  `"on-demand"`), `wifi-idle-off = 3.0` (minutes). L'ancien `wifi = true|false` n'est pas repris :
  l'utilisateur met son fichier à jour au déploiement (un booléen restant empêche Plato de démarrer).
- Textes d'interface exacts : « Synchronisation… », « Synchronisation… 14 s », « Connexion au
  Wi-Fi… », « Connexion au Wi-Fi… 12 s », « En pause · 3 en attente », « Wi-Fi éteint · 3 en
  attente », « Hors ligne · 3 en attente », « Synchroniser », « Synchroniser et reprendre », sous-menu
  « Wi-Fi » : « Toujours allumé », « Autorisé », « Éteint ». « Wi-Fi » avec un trait d'union ASCII.
- Délai d'attente du Wi‑Fi 45 s (inchangé), compteur après 10 s, toutes les 2 s, jamais pendant
  « Téléchargement N/M », jamais après le statut final.
- Log : `eprintln!` préfixé `reader-hub: ` ou `wifi: `, heure locale `%Y-%m-%d %H:%M:%S`.
- Le gestionnaire n'écrit jamais `settings.wifi` ; seul le sous-menu « Wi-Fi » l'écrit.
- Kindle Voyage : compile et se comporte au moins comme avant ; `kindle::prepare_settings` met
  `WifiMode::OnDemand`.
- Vérifications : `cargo test -p plato-core` et `cargo check -p plato -p emulator`, sans warning nouveau.

## Review Focus

1. **Radio laissée allumée par Nickel au démarrage** : Plato ne la coupe pas, l'adopte et l'éteint
   après `wifi-idle-off` (Task 5 `adopts_live_radio`, Task 7).
2. **Radio éteinte sous un usage en cours** : une synchro qui attend ou un fetcher en cours empêche
   l'extinction pour inactivité (Task 5 `use_in_flight_blocks_idle_off`).
3. **Mise en veille pendant une synchro qui attend la radio** : radio éteinte, pas rallumée au réveil
   (sauf `"always"`), le worker finit en pause après son délai (Task 5 `suspend_resume`).
4. **Changement de position pendant la pause** : pause levée ; vers `"off"` statut « Wi-Fi éteint »
   et menu « Synchroniser » (Task 6 `mode_change_lifts_hold`).
5. **Statut de compteur publié après le statut final** (Task 3 `long_request_shows_elapsed`).

---

## Phase 1 — Synchro (branche `sync-wifi-battery`)

### Task 1: « Pas de réseau » distinct de « serveur injoignable »

**Files:**
- Modify: `crates/core/src/reader_hub/domain/ports.rs` (`HubError`)
- Modify: `crates/core/src/reader_hub/adapters/wire.rs:178-184` (`checked`), test
  `http_statuses_map_to_hub_errors`
- Modify: `crates/core/src/reader_hub/worker.rs` (`match` exhaustif dans `post`)

**Interfaces:**
- Produces: `HubError::NoNetwork` — connexion impossible (`reqwest::Error::is_connect()` : DNS, pas
  de route, refus). Délais dépassés et statuts non 2xx restent `Unreachable`.

- [ ] **Step 1: Test** — dans `http_statuses_map_to_hub_errors`, le port fermé attend
  `Err(HubError::NoNetwork)`.
- [ ] **Step 2: Run** `cargo test -p plato-core http_statuses_map_to_hub_errors` — FAIL.
- [ ] **Step 3: Implement** ; dans le worker, `NoNetwork` traité comme `Unreachable` (Task 2 le remplace).
- [ ] **Step 4: Run** `cargo test -p plato-core reader_hub` — PASS.
- [ ] **Step 5: Commit** `fix(reader-hub): tell a missing network from an unreachable server`

### Task 2: Requête d'abord, radio seulement faute de réseau, log

**Files:**
- Modify: `crates/core/src/reader_hub/worker.rs`, `crates/core/src/reader_hub/ui.rs`
- Modify: `crates/core/tests/reader_hub_integration.rs`

**Interfaces:**
- Consumes: `HubError::NoNetwork`.
- Produces:
  - `Command::Sync { manual: bool, may_ask_wifi: bool }` remplace `Sync { online }`. Les synchros
    regroupées pendant une passe : `manual` et `may_ask_wifi` sont des OU.
  - `pub(crate) struct Timing { pub wifi_wait: Duration, pub progress_every: Duration, pub show_after: Duration, pub tick: Duration }`,
    `Default` = 45 s, 2 s, 10 s, 2 s. `spawn_with(hub, store, dir, open, timing: Timing, notices: impl Fn(Notice) + Send + Sync + 'static)`.
    `notices` est `Sync` pour le fil du compteur (Task 3).
  - `Notice::WantWifi(bool)` garde son nom ; sens à partir d'ici : `true` = « j'ai besoin du réseau »,
    `false` = « je n'en ai plus besoin ». Émis par paires.
  - `ui.rs` : `sync(context, manual: bool)` ; manuelle seulement depuis « Synchroniser »
    (`home/mod.rs:1574`). En phase 1, `may_ask_wifi` vaut toujours `true` ; `always_online` disparaît
    de `Session` et de `ui::start` (app et émulateur mis à jour). `save_link` envoie `Save` puis
    `sync(context, false)` sans condition.

Déroulé de `sync` : statut `Syncing`, log de début ; `post()` (qui rend `Err(NoNetwork)` sans
finaliser, tout autre cas finalisé comme aujourd'hui). Sur `NoNetwork` : si `!may_ask_wifi`, finir
`Offline` tout de suite ; sinon `WantWifi(true)`, attendre `NetUp` jusqu'à `timing.wifi_wait`
(les autres commandes s'appliquent pendant l'attente comme aujourd'hui) ; prête → `post()` à nouveau,
un second `NoNetwork` finit en `Unreachable` ; délai écoulé → `Offline`. Puis `WantWifi(false)`.
Log de fin : déclencheur, `SyncResult`, durée en secondes, radio demandée ou non, `HubError` le cas
échéant — par exemple `reader-hub: 2026-12-01 19:04:33 sync auto: Offline after 45 s, Wi-Fi asked`.

Tests (`worker.rs`) : constantes `AUTO`, `MANUAL` (`may_ask_wifi: true`), `AUTO_NO_WIFI`
(`may_ask_wifi: false`) ; « hors ligne » = `Err(HubError::NoNetwork)` en tête de `FakeHub::replies`.

- [ ] **Step 1: Tests**
  - `online_sync_never_asks_wifi` (ex-`worker_posts_queue_and_applies_reply` avec `AUTO`) : aucun
    `WantWifi`.
  - `no_network_asks_wifi_then_syncs_on_netup` : `[NoNetwork]` puis fixture ; `AUTO`, `NetUp` →
    `hub.sent.len() == 2`, notices `Status(Syncing)`, `WantWifi(true)` … `WantWifi(false)`, statut
    final `synced()`.
  - `worker_gives_up_without_network` (adapté) : `wifi_wait` 20 ms → `hub.sent.len() == 1`,
    `state.queue.len() == 1`, statut final `Offline(1)`, dernier notice `WantWifi(false)`.
  - `no_network_without_right_to_ask_ends_at_once` : `[NoNetwork]`, `AUTO_NO_WIFI` avec `wifi_wait`
    45 s → se termine sans `WantWifi`, statut final `Offline(1)` (le test ne bloque pas).
  - `server_error_does_not_ask_wifi` : `[Unreachable]` → aucun `WantWifi`, `Unreachable`.
  - `second_no_network_is_unreachable` : `[NoNetwork, NoNetwork]`, `AUTO`, `NetUp` → `Unreachable`,
    `WantWifi(false)` émis.
  - `syncs_coalesce` (adapté) : pendant une passe bloquée, `[AUTO, MANUAL, AUTO]` → une passe de plus.
- [ ] **Step 2: Run** `cargo test -p plato-core reader_hub` — FAIL.
- [ ] **Step 3: Implement** ; mettre à jour `ui.rs`, `home/mod.rs`, `app.rs:493`, `emulator/src/main.rs:283`
  et le test d'intégration (`Command::Sync { manual: true, may_ask_wifi: true }`).
- [ ] **Step 4: Run** `cargo test -p plato-core reader_hub` et `cargo check -p plato -p emulator` — PASS.
- [ ] **Step 5: Commit** `feat(reader-hub): try the server first, ask for Wi-Fi only without a network`

### Task 3: Compteur de temps écoulé

**Files:**
- Modify: `crates/core/src/reader_hub/worker.rs` (+ motifs du test d'intégration si besoin)

**Interfaces:**
- Consumes: `Timing { show_after, tick }`.
- Produces: `StatusLine::Syncing(Option<u64>)`, `StatusLine::Connecting(Option<u64>)` (secondes
  entières depuis le début de la synchro). Affichage : `Syncing(None)` « Synchronisation… »,
  `Syncing(Some(14))` « Synchronisation… 14 s », `Connecting(None)` « Connexion au Wi-Fi… »,
  `Connecting(Some(12))` « Connexion au Wi-Fi… 12 s ».

Début : `Syncing(None)` ; début d'attente : `Connecting(None)` ; retour à la requête : `Syncing(..)`.
Passé `show_after`, la phase courante est republiée avec le temps tous les `tick`, sauf pendant le
téléchargement. Un fil (`thread::scope` dans `sync`) lit la phase dans un état partagé ; il est arrêté
et joint **avant** le statut final.

- [ ] **Step 1: Tests**
  - `status_line_is_french` : les quatre libellés.
  - `quick_sync_shows_no_elapsed` : `Timing::default()`, `AUTO` → statuts exactement
    `[Syncing(None), downloading(0, 2), downloading(2, 2), synced()]`.
  - `long_request_shows_elapsed` : `gated()`, `show_after` 0, `tick` 10 ms ; `AUTO`, attendre
    l'entrée, dormir 50 ms, relâcher → au moins un `Syncing(Some(_))`, dernier statut `synced()`, aucun
    `Syncing(Some(_))` après un `Downloading`.
  - `wifi_wait_shows_connecting_elapsed` : `[NoNetwork]`, `wifi_wait` 50 ms, `show_after` 0, `tick`
    10 ms → `Connecting(None)` puis au moins un `Connecting(Some(_))`, dernier statut `Offline(_)`.
- [ ] **Step 2: Run** `cargo test -p plato-core reader_hub` — FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test -p plato-core reader_hub` deux fois — PASS.
- [ ] **Step 5: Commit** `feat(reader-hub): show how long a sync has been running`

---

## Phase 2 — Gestionnaire Wi‑Fi (branche `wifi-manager`)

### Task 4: Réglage `wifi` à trois positions et `wifi-idle-off`

**Files:**
- Create: `crates/core/src/wifi.rs` (déclaré dans `crates/core/src/lib.rs`)
- Modify: `crates/core/src/settings/mod.rs:121,695` ; `crates/plato/src/kindle.rs:42`

**Interfaces:**
- Produces:
  - `pub enum WifiMode { Always, OnDemand, Off }` (`Default` = `OnDemand`, serde kebab-case :
    `"always"`, `"on-demand"`, `"off"`).
  - `Settings.wifi: WifiMode`, sérialisé en chaîne. Pas de lecture de l'ancien booléen.
  - `Settings.wifi_idle_off: f32` (`wifi-idle-off`, défaut `3.0`, minutes).

Les usages existants de `settings.wifi` comme booléen cessent de compiler : les remplacer
provisoirement par `settings.wifi == WifiMode::Always` pour garder le comportement jusqu'à la Task 7.

- [ ] **Step 1: Tests** (`settings`) : `wifi = "off"` → `Off` ; absent → `OnDemand` et `wifi_idle_off == 3.0` ; un `Settings` sérialisé
  contient `wifi = "on-demand"`.
- [ ] **Step 2: Run** `cargo test -p plato-core settings` — FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test -p plato-core` et `cargo check -p plato -p emulator` — PASS.
- [ ] **Step 5: Commit** `feat(wifi): three-position Wi-Fi setting`

### Task 5: L'automate du gestionnaire

**Files:**
- Modify: `crates/core/src/wifi.rs`

**Interfaces:**
- Consumes: `WifiMode`.
- Produces (tout est pur : aucune E/S, `now: Instant` passé en paramètre) :
  - `pub enum Radio { Off, On, Connected(Option<u8>) }` (niveau de signal 0..=3, `None` = inconnu).
  - `pub enum Use { Explicit, Automatic }`.
  - `pub enum Action { SwitchOn, SwitchOff, Scan }`.
  - `pub struct WifiManager` :
    - `new(mode: WifiMode, idle_off: Duration, radio: Radio, now: Instant) -> (Self, Option<Action>)` —
      adopte une radio déjà allumée comme allumée à la demande ; en `Always`, `SwitchOn` si `Off`.
    - `mode()`, `radio()`, `may_switch_on(use_: Use) -> bool` (`Explicit` toujours ; `Automatic`
      seulement hors `Off`).
    - `request(&mut self, use_: Use, now) -> Result<Option<Action>, Denied>` — `SwitchOn` si éteinte
      et permis ; `Scan` si `Explicit` et radio `On` (pas connectée) ; `Ok(None)` si connectée ;
      `Err(Denied)` si `Automatic` en `Off` avec radio éteinte. Compte comme un début d'usage
      (sauf `Err`).
    - `release(&mut self, now)` — fin d'un usage (compteur d'usages en cours ; l'horloge d'inactivité
      repart de `now`).
    - `observe(&mut self, radio: Radio, now) -> bool` — état lu sur la machine ; vrai si la radio
      vient de passer à `Connected` (l'appelant émet `NetUp`).
    - `tick(&mut self, now) -> Option<Action>` — `SwitchOff` si la radio a été allumée à la demande,
      aucun usage en cours, et `idle_off` écoulé depuis le dernier usage. Jamais en `Always`.
    - `set_mode(&mut self, mode, now) -> Option<Action>` — vers `Always` : `SwitchOn` si éteinte ; vers
      une autre position : la radio en cours suit la règle d'inactivité.
    - `suspend(&mut self) -> Option<Action>` (`SwitchOff` si allumée ; oublie les usages) et
      `resume(&mut self, now) -> Option<Action>` (`SwitchOn` seulement en `Always`).

- [ ] **Step 1: Tests** (`wifi.rs`, `mod tests`, horloge = `Instant` de base + durées)
  - `explicit_always_allowed` / `automatic_denied_when_off` / `automatic_allowed_on_demand`.
  - `connected_radio_is_used_in_any_mode` : `Off`, radio `Connected` → `request(Automatic)` =
    `Ok(None)`.
  - `explicit_on_unconnected_radio_scans` : radio `On` → `request(Explicit)` = `Ok(Some(Scan))`.
  - `idle_off_after_delay` : `OnDemand`, `request` + `release` à t0 → `tick(t0 + 2 min 59 s)` = `None`,
    `tick(t0 + 3 min)` = `Some(SwitchOff)`.
  - `use_in_flight_blocks_idle_off` : `request` sans `release` → `tick(t0 + 1 h)` = `None`.
  - `always_never_idles` et `always_switches_on_at_start`.
  - `adopts_live_radio` : `new(Off mode, .., Radio::Connected(None), t0)` → pas d'action, `radio()`
    connectée, `tick(t0 + 3 min)` = `SwitchOff`.
  - `suspend_resume` : `OnDemand` allumée → `suspend` = `SwitchOff`, `resume` = `None` ; `Always` →
    `resume` = `SwitchOn`.
  - `observe_reports_new_connection` : `On` → `Connected` vrai une fois, puis faux.
  - `mode_change_to_always_switches_on`.
- [ ] **Step 2: Run** `cargo test -p plato-core wifi::` — FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test -p plato-core wifi::` — PASS.
- [ ] **Step 5: Commit** `feat(wifi): the Wi-Fi manager's state machine`

### Task 6: Pause et retenue dans le worker

**Files:**
- Modify: `crates/core/src/reader_hub/worker.rs`

**Interfaces:**
- Consumes: `Command::Sync { manual, may_ask_wifi }` (Task 2).
- Produces:
  - `StatusLine::Offline(usize)` s'affiche désormais « Hors ligne · 3 en attente » ;
    `StatusLine::Paused(usize)` « En pause · 3 en attente » ; `StatusLine::WifiOff(usize)`
    « Wi-Fi éteint · 3 en attente ».
  - `Command::ModeChanged { may_ask_wifi: bool }` (la position a changé).

État en mémoire du worker : `hold: Option<Hold>` avec `Hold::Paused` ou `Hold::WifiOff` (jamais
enregistré). Règles :
- Synchro auto pendant une retenue : rien n'est envoyé ; la retenue prend le genre que dicte la
  demande (`may_ask_wifi` → `Paused`, sinon `WifiOff`) et son statut est republié avec le compte à jour.
- Synchro manuelle : lève la retenue, part.
- Synchro auto `may_ask_wifi` finie en `Offline` après l'attente → `Hold::Paused`, statut `Paused(n)`.
- Synchro auto `!may_ask_wifi` finie sur `NoNetwork` → `Hold::WifiOff`, statut `WifiOff(n)`.
- Synchro manuelle finie en `Offline` → statut `Offline(n)` et `Hold::Paused` (la synchro auto
  suivante le corrige en `WifiOff` si la position l'exige).
- `NetUp` hors attente avec une retenue : lève la retenue, lance une synchro auto
  (`may_ask_wifi` courant).
- `ModeChanged { may_ask_wifi }` : lève la retenue ; si `may_ask_wifi`, lance une synchro auto ; sinon
  publie `WifiOff(n)` si quelque chose est en attente (n > 0), et pose `Hold::WifiOff`.
- Les échecs `Unreachable` / `Unauthorized` ne posent pas de retenue.

- [ ] **Step 1: Tests**
  - `status_line_is_french` : les trois libellés.
  - `offline_pauses_auto_syncs` : `[NoNetwork]`, `wifi_wait` 20 ms, `AUTO` → `Paused(1)` ; `AUTO` →
    `hub.sent.len() == 1`, `Paused(1)` republié ; `NetUp` → `hub.sent.len() == 2`, `synced()`.
  - `wifi_off_holds_auto_syncs` : `[NoNetwork]`, `AUTO_NO_WIFI` → `WifiOff(1)` ; `AUTO_NO_WIFI` →
    `hub.sent.len() == 1`.
  - `manual_sync_lifts_hold` : après `Paused`, `MANUAL` → `hub.sent.len() == 2`.
  - `mode_change_lifts_hold` : après `Paused`, `ModeChanged { may_ask_wifi: false }` → `WifiOff(1)`,
    pas d'envoi ; `ModeChanged { may_ask_wifi: true }` → une synchro part.
  - `unreachable_does_not_hold` : `[Unreachable]`, `AUTO`, `AUTO` → `hub.sent.len() == 2`.
  - `held_changes_are_still_recorded` : pendant `Paused`, `Save(url)` puis `AUTO` → `Paused(2)`.
- [ ] **Step 2: Run** `cargo test -p plato-core reader_hub` — FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test -p plato-core reader_hub` — PASS.
- [ ] **Step 5: Commit** `feat(reader-hub): hold automatic syncs while offline or with Wi-Fi off`

### Task 7: Brancher le gestionnaire partout

**Files:**
- Modify: `crates/core/src/context.rs` (champ `wifi: WifiManager`)
- Modify: `crates/core/src/view/mod.rs` (`Event::SetWifi(bool)` → `Event::RequestNetwork(Use)` ;
  `EntryId::ToggleWifi` → `EntryId::SetWifiMode(WifiMode)` ; `Event::WifiChanged`)
- Modify: `crates/core/src/view/common.rs:109-111` (sous-menu « Wi-Fi » en `RadioButton`)
- Modify: `crates/core/src/view/wikipedia/mod.rs:100,391-404`, `crates/core/src/view/translate/mod.rs:92,320-330`
- Modify: `crates/core/src/view/home/mod.rs:1305,1324-1360` (fetchers), `:1011-1013,1568-1577`
  (menu de la ligne d'état)
- Modify: `crates/core/src/reader_hub/ui.rs`
- Modify: `crates/plato/src/app.rs` (démarrage 457, veille 902, réveil 217, partage USB 982,
  `set_wifi` 247, `SetWifi`/`ToggleWifi` 1273-1278, `WantWifi` 1288, `NetUp` 754-775, `VoyageWifi` 546)
- Modify: `crates/emulator/src/main.rs:605-618`
- Modify: `README.md` (le réglage Wi‑Fi à trois positions dans la liste de ce qu'ajoute reader-kobo)

**Interfaces:**
- Consumes: `WifiManager`, `Use`, `Action`, `Radio` (Task 5) ; `Command::ModeChanged`,
  `StatusLine::Paused` (Task 6).
- Produces: `fn apply_wifi(action: Action, reason: &str, context: &mut Context, voyage_wifi: Option<&Sender<bool>>)`
  dans `app.rs` (scripts `wifi-enable.sh` / `wifi-disable.sh`, `wpa_cli -i "$INTERFACE" scan` puis
  `reassociate` pour `Scan`, canal Voyage ; à l'extinction `context.online = false`) et
  `fn read_radio() -> Radio` (module chargé / interface présente → `On`, `scripts/ip.sh` non vide →
  `Connected(None)` ; le signal vient en phase 3). Chaque `apply_wifi` écrit une ligne de log avec la
  raison.

Câblage :
- **Démarrage** : `WifiManager::new(settings.wifi, idle_off, read_radio(), now)` remplace le script de
  démarrage ; appliquer l'action rendue.
- **Sondage** : un fil envoie `Event::WifiPoll` toutes les 3 s ; à la réception, si
  `context.wifi.radio() != Radio::Off`, `observe(read_radio())` (vrai → `context.online = true` et
  `DeviceEvent::NetUp`) ; dans tous les cas `tick(now)` et appliquer l'action. Un changement d'état
  émet `Event::WifiChanged` (utilisé en phase 3).
- **`NetUp` d'udhcpc** : `observe(Radio::Connected(None))` puis comportement actuel.
- **Veille / partage USB / réveil** : `suspend()` / `resume()` et appliquer.
- **Menu** : `SetWifiMode(m)` écrit `settings.wifi`, appelle `set_mode`, applique, puis
  `reader_hub::mode_changed(context)` (envoie `ModeChanged { may_ask_wifi: wifi.may_switch_on(Use::Automatic) }`).
- **Wikipédia / traduction** : au lieu de `SetWifi(true)`, `RequestNetwork(Use::Explicit)` ; `app.rs`
  appelle `request` et applique ; fin d'usage (`release`) quand la vue reçoit sa réponse ou se ferme
  (au plus simple : `release` immédiatement après la requête — l'horloge d'inactivité couvre la suite).
- **Fetchers** : argument `wifi` = `context.wifi.radio() != Radio::Off` ; `setWifi(true)` →
  `RequestNetwork(Use::Automatic)` ; `setWifi(false)` → `release` ; un usage compté du lancement du
  processus à sa fin.
- **reader-hub** (`ui.rs`) : `sync(context, manual)` calcule `may_ask_wifi = manual ||
  context.wifi.may_switch_on(Use::Automatic)` ; `want_wifi` et `wifi_ours` disparaissent :
  `WantWifi(true)` → `RequestNetwork(Use::Explicit)` si la synchro est manuelle, sinon `Automatic`
  (le worker ne la demande que s'il en a le droit) ; `WantWifi(false)` → `release`. Pour savoir si la
  synchro en cours est manuelle, `Notice::WantWifi` porte le déclencheur : `Notice::WantWifi { on: bool, manual: bool }`.
  Menu de la ligne d'état : « Synchroniser et reprendre » quand le statut courant est `Paused(_)`.
- **Émulateur** : même gestionnaire ; `apply_wifi` simulé (`SwitchOn` → `NetUp` après 2 s comme
  aujourd'hui), `read_radio` rend l'état simulé.

- [ ] **Step 1: Tests** — la logique est couverte par les Tasks 5 et 6 ; ajouter dans `ui.rs` un test
  de `may_ask_wifi` si la fonction est extraite en pur (`fn may_ask_wifi(manual: bool, mode: WifiMode) -> bool`).
- [ ] **Step 2: Implement** le câblage.
- [ ] **Step 3: Run** `cargo test -p plato-core` et `cargo check -p plato -p emulator` — PASS ;
  `grep -rn "settings.wifi" crates` ne montre plus que le sous-menu, la lecture au démarrage et
  `kindle.rs`.
- [ ] **Step 4: Émulateur** (`./run-emulator.sh`, `tools/emu`, stack reader-hub locale) : sous-menu
  « Wi-Fi » à trois choix, la position est relue après redémarrage ; une synchro passe ; position
  « Éteint » + stack arrêtée → « Wi-Fi éteint · N en attente » sans attente ; retour en « Autorisé »
  → synchro relancée.
- [ ] **Step 5: Commit** `feat(wifi): route every Wi-Fi use through the manager`

---

## Phase 3 — Indicateur (branche `wifi-indicator`)

### Task 8: Force du signal

**Files:**
- Modify: `crates/core/src/wifi.rs` ; `crates/plato/src/app.rs` (`read_radio`)

**Interfaces:**
- Produces: `pub fn signal_level(proc_net_wireless: &str, interface: &str) -> Option<u8>` — lit la
  colonne « link quality » de l'interface et la ramène à 1..=3 (seuils au choix du constructeur,
  documentés) ; `None` si l'interface manque ou si la ligne est illisible. `read_radio` s'en sert pour
  `Connected(level)`.

- [ ] **Step 1: Tests** : un extrait réel de `/proc/net/wireless` (format à deux lignes d'en-tête,
  puis `wlan0: 0000   54.  -56.  -256 …`) → `Some(_)` cohérent avec les seuils ; interface absente →
  `None` ; texte vide → `None`. Si possible, relever le contenu réel sur la Libra (lecture via
  l'utilisateur) et l'utiliser comme fixture.
- [ ] **Step 2: Run** `cargo test -p plato-core wifi::` — FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** — PASS.
- [ ] **Step 5: Commit** `feat(wifi): read the signal level`

### Task 9: Indicateur dans la barre du haut

**Files:**
- Create: `icons/wifi-1.svg`, `icons/wifi-2.svg`, `icons/wifi-3.svg`, `icons/wifi-connected.svg`
  (connecté sans niveau), `icons/wifi-searching.svg` (grisé), dans le style des icônes existantes
  (même `viewBox` et épaisseur de trait que `frontlight.svg`)
- Create: `crates/core/src/view/wifi_indicator.rs` (sur le modèle de `view/battery.rs`)
- Modify: `crates/core/src/view/top_bar.rs` ; `crates/core/src/view/mod.rs`

**Interfaces:**
- Consumes: `Event::WifiChanged`, `context.wifi.radio()`.
- Produces: `WifiIndicator` qui se redessine sur `Event::WifiChanged` ; vide quand `Radio::Off`.
  Toucher l'indicateur ouvre le sous-menu « Wi-Fi » (même entrée que le menu principal).

Placement : entre l'heure et la batterie ; l'heure recule d'une case (`4*side` → `5*side`), le titre
rétrécit d'autant. Les accès par index de `TopBar` (`child_mut(4)` pour la luminosité,
`children[2]`, `children[3]`) sont décalés en conséquence — les remplacer par une recherche par type
si c'est plus sûr.

- [ ] **Step 1: Implement** le widget, les icônes, l'insertion dans `TopBar`.
- [ ] **Step 2: Run** `cargo test -p plato-core` et `cargo check -p plato -p emulator` — PASS.
- [ ] **Step 3: Émulateur** : capture de la barre du haut dans les trois états (éteinte, allumée non
  connectée, connectée) ; le toucher ouvre le sous-menu ; l'heure et la luminosité restent à leur
  place et réagissent comme avant.
- [ ] **Step 4: Commit** `feat(wifi): Wi-Fi indicator in the top bar`

### Task 10: Vérification sur la liseuse (par l'utilisateur)

- [ ] Build (`tools/kobo-build.sh`), copie dans `.adds/reader-kobo/`, et dans le même temps remplacer
  `wifi = true` par `wifi = "on-demand"` dans `Settings.toml`.
- [ ] Position « Autorisé », hors de portée : fermer un article → « Connexion au Wi-Fi… N s », puis
  « En pause · N en attente » ; l'article suivant ne relance rien ; le menu dit « Synchroniser et
  reprendre ».
- [ ] Passage par Nickel puis retour : la radio n'est pas coupée, la synchro passe tout de suite.
- [ ] « Toujours allumé » loin de chez soi, puis partage de connexion allumé : connexion seule ou via
  « Synchroniser » (recherche forcée).
- [ ] Radio éteinte 3 minutes après la dernière synchro ; indicateur conforme ; lignes `reader-hub:`
  et `wifi:` dans `info.log` ; `/proc/net/wireless` relevé pour ajuster les seuils.
