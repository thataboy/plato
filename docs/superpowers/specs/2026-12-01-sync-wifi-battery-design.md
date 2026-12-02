# Wi‑Fi et synchro reader-hub : batterie, modes, indicateur

## Pourquoi

Journée du 1er décembre 2026 en déplacement (Kobo Libra H₂O, partage de connexion) : batterie vidée,
synchros bloquées sur « Synchronisation… » puis « Hors ligne », passage obligé par Nickel pour changer
de réseau, et, au retour à la maison, synchro en échec alors que la liseuse était connectée.

`info.log` et `Settings.toml` de la liseuse montrent :

1. **`wifi = true` enregistré par erreur.** Le Wi‑Fi allumé par une synchro passe par `set_wifi`, qui
   écrit `context.settings.wifi = true`. Quitter Plato pendant ce temps enregistre ce réglage : le Wi‑Fi
   est rallumé à chaque réveil, toute la journée, et la synchro ne l'éteint plus. Wikipédia et la
   traduction font de même (`Event::SetWifi(true)`, jamais éteint).
2. **En ligne invisible après Nickel.** `context.online` et `DeviceEvent::NetUp` ne viennent que de
   l'uevent `network bound` du `udhcpc` lancé par `wifi-enable.sh`. Si Nickel a laissé le Wi‑Fi
   connecté, le module est chargé, le script sort aussitôt, l'événement ne vient jamais : la synchro
   attend 45 s puis affiche « Hors ligne » alors que la liseuse est connectée.
3. **Aucune retenue hors ligne.** Chaque fermeture d'article relance une synchro qui allume le Wi‑Fi et
   attend 45 s, même juste après un échec.
4. **Rien ne montre l'état réel de la radio**, et la case « Enable WiFi » de Plato mélange l'intention
   (« garde la radio allumée ») et l'état.
5. **Aucune trace** dans `info.log` des synchros ni de leurs échecs.

## Objectifs

- Une seule source de vérité pour la radio : un réglage à trois positions qui dit ce qui est permis,
  et un indicateur qui montre l'état réel.
- Une synchro réussit dès qu'il y a du réseau, quelle que soit la façon dont il a été obtenu.
- En déplacement, aucune tentative répétée qui vide la batterie, et un statut qui dit clairement quand
  la synchro automatique est en pause.
- Une synchro longue montre qu'elle avance et dit si elle attend le Wi‑Fi ou le serveur.
- Chaque synchro laisse une trace exploitable dans `info.log`.

## Non-objectifs

- Choisir ou ajouter un réseau Wi‑Fi dans Plato (on passe par Nickel).
- Les gestes de luminosité (conçus séparément).
- Le portage Kindle Voyage au-delà de continuer à compiler et à se comporter au moins comme avant.

## Anti-objectifs

- Un état interne enregistré dans `Settings.toml` (c'est ce qui a produit `wifi = true`).
- Une action automatique qui allume la radio en position « Éteint ».
- Une synchro automatique qui attend en silence : la pause doit se lire dans la ligne d'état.
- Perdre des liens « Ajouter à Readeck » ou des états de lecture : ils restent en file d'attente.
- Des mots français dans `Settings.toml`.

## Approches considérées

- **Gestionnaire Wi‑Fi unique pour tout Plato** (choisie) : un module de `crates/core` est le seul à
  piloter la radio ; synchro, Wikipédia, traduction, fetchers, menu, veille passent par lui. Le
  réglage `wifi` de Plato devient à trois valeurs. Une seule source de vérité ; contrepartie : le code
  Wi‑Fi de Plato est modifié à ses six points d'usage, le fork s'éloigne un peu d'upstream.
- **Gestionnaire dans `reader_hub`, réglage de Plato laissé en place** : deux champs Wi‑Fi dans
  `Settings.toml` dont un état interne enregistré (le mécanisme de la fuite), et autant d'endroits de
  Plato à intercepter. Écartée.
- **Interrupteur « Synchro auto » séparé + case Wi‑Fi de Plato** (premier plan) : quatre combinaisons
  dont deux incohérentes, case de menu qui ment pendant une synchro. Écartée.

## Conception

### Le réglage Wi‑Fi

`Settings.toml`, au niveau racine (remplace `wifi = true|false`) :

```toml
wifi = "on-demand"        # "always" | "on-demand" | "off"
wifi-idle-off = 3.0       # minutes sans usage du réseau avant d'éteindre une radio allumée à la demande
```

- `"always"` (« Toujours allumé ») : radio allumée tant que la liseuse est éveillée ; éteinte en veille
  et pendant le partage USB, rallumée au réveil.
- `"on-demand"` (« Autorisé ») : radio éteinte au repos ; gestes explicites et actions automatiques
  peuvent l'allumer. Valeur par défaut.
- `"off"` (« Éteint ») : radio éteinte au repos ; seuls les gestes explicites peuvent l'allumer.
- Ancien format : pas repris. L'utilisateur remplace `wifi = true` par la nouvelle valeur dans son
  `Settings.toml` au déploiement (un booléen restant empêche Plato de lire ses réglages et de démarrer).
- `wifi-idle-off` défaut `3.0`, en minutes comme `auto-suspend`.

### Qui peut allumer la radio

- **Geste explicite** : « Synchroniser » touché par l'utilisateur, une recherche ou un article
  Wikipédia, une traduction. Allume la radio dans les trois positions.
- **Action automatique** : synchro après fermeture d'un document, « Marquer comme », sélection de la
  bibliothèque Reader hub, démarrage, « Ajouter à Readeck », demandes `setWifi` des fetchers (hooks).
  N'allume la radio qu'en `"on-demand"` (en `"always"` elle l'est déjà).
- Toute action, automatique ou non, peut **utiliser** une radio déjà allumée et connectée, quelle que
  soit la position.
- Une radio allumée à la demande s'éteint après `wifi-idle-off` minutes sans usage du réseau (dernier
  début ou fin d'usage par la synchro, Wikipédia, la traduction), et à la mise en veille. Elle n'est
  pas rallumée au réveil.
- Choisir « Éteint » éteint la radio tout de suite, ou dès la fin des usages en cours s'il y en a,
  sans attendre `wifi-idle-off`.

### Le gestionnaire Wi‑Fi

Un module de `crates/core` (hors `reader_hub/` : il sert tout Plato), seul à piloter la radio :

- Il connaît la position, l'état réel, et le dernier usage.
- **État réel** à trois valeurs : éteinte, allumée non connectée, connectée (avec une force de signal).
  « Connectée » = une adresse IP est attribuée (comme `scripts/ip.sh`), vérifiée périodiquement tant
  que la radio est allumée, et pas seulement via l'uevent `network bound`. Au passage à « connectée »,
  il met `context.online` à jour et émet `DeviceEvent::NetUp` (Wikipédia, traduction, fetchers et
  synchro l'attendent déjà). C'est ce qui corrige le retour depuis Nickel.
- **Force du signal** : lue dans `/proc/net/wireless` (à confirmer sur la Libra H₂O), ramenée à trois
  niveaux. Si elle est illisible, l'indicateur montre « connecté » sans niveau.
- Pour allumer et éteindre, il appelle ce que `app.rs` lui fournit : les scripts `wifi-enable.sh` /
  `wifi-disable.sh` sur Kobo, le canal `voyage_wifi` sur Voyage. Il n'écrit jamais le réglage.
- Le choix de position dans le menu est la seule chose qui écrit `wifi` dans les réglages.

Les usages actuels de `settings.wifi` (menu, veille, réveil, partage USB, Wikipédia, traduction,
fetchers, émulateur, `kindle.rs`) passent tous par lui.

**Au démarrage de Plato** *(choix de conception)* : le gestionnaire ne coupe pas une radio déjà
allumée (laissée connectée par Nickel). Il l'adopte comme une radio allumée à la demande : état
initial lu sur la machine (allumée / connectée), vérification de l'adresse IP active, extinction après
`wifi-idle-off` comme toute radio allumée à la demande, quelle que soit la position (en `"off"`, c'est
l'utilisateur qui l'a allumée dans Nickel : un geste explicite). En `"always"`, il l'allume si elle ne
l'est pas. Le script de démarrage actuel (`wifi-enable.sh` / `wifi-disable.sh` selon `settings.wifi`)
disparaît au profit de cette règle.

**Fetchers (hooks)** *(choix de conception)* : l'interface externe ne change pas. L'argument `wifi`
passé au programme vaut `true` si la radio est allumée à cet instant, `online` reste tel quel.
`setWifi(true)` est une action automatique (allume la radio seulement en `"on-demand"`) ;
`setWifi(false)` signale la fin de l'usage du fetcher, sans éteindre une radio en `"always"` ni une
radio encore utilisée par autre chose. Un fetcher en cours d'exécution compte comme un usage du
réseau, de son lancement à la fin de son processus : la radio ne s'éteint pas pour inactivité sous
lui.

### Le menu

L'entrée « Enable WiFi » du menu principal (`view/common.rs`) devient un sous-menu « Wi-Fi » à trois
choix exclusifs : « Toujours allumé », « Autorisé », « Éteint ». Toucher l'indicateur ouvre ce même
sous-menu.

### L'indicateur

Dans la barre du haut (`view/top_bar.rs`), à gauche de la batterie :

```
 ⌂  Reader hub           19 h 52    ▂▄▆  ▮▮▮▯  ☀  ☰     connectée, signal
 ⌂  Reader hub           19 h 52    ▂▄▆  ▮▮▮▯  ☀  ☰     grisée : allumée, pas connectée
 ⌂  Reader hub           19 h 52    ▂▄̸▆  ▮▮▮▯  ☀  ☰     grisée et barrée : radio éteinte
```

Icônes SVG dans `icons/`, un éventail Wi‑Fi comme celui de Nickel : arcs inactifs en gris, point et
arcs du niveau en noir ; tout gris pendant la recherche ; tout noir au niveau 3 ou si le niveau est
inconnu ; gris barré de noir quand la radio est éteinte. L'indicateur est donc toujours visible et
toujours touchable. Le rafraîchissement se fait aux changements d'état, pas en continu.

### La synchro

- **Requête d'abord.** Une synchro commence par tenter la requête, sans regarder `context.online`.
  Un échec de connexion (DNS, pas de route, connexion refusée : `reqwest::Error::is_connect()`) est
  un « pas de réseau » (`HubError::NoNetwork`) ; un délai dépassé ou une réponse non 2xx reste
  « serveur injoignable ».
- **Pas de réseau** : si la synchro a le droit d'allumer la radio (manuelle, ou automatique en
  `"on-demand"`), elle la demande au gestionnaire et attend jusqu'à 45 s une connexion (`NetUp`), puis
  retente ; un nouveau « pas de réseau » finit en « Serveur injoignable ». Sinon (automatique en
  `"off"`), elle finit tout de suite, sans attendre.
- **Nouvelle recherche** : une synchro manuelle qui trouve la radio allumée mais pas connectée (par
  exemple en `"always"`, loin de tout réseau connu, quand l'utilisateur vient d'allumer son partage de
  connexion) force une recherche immédiate (`wpa_cli scan` puis reconnexion, via le gestionnaire)
  avant d'attendre. Sans geste, `wpa_supplicant` recherche déjà seul régulièrement ; le gestionnaire
  voit l'adresse arriver et la pause se lève. L'intervalle de recherche et l'obtention d'un bail en
  arrière-plan (`udhcpc -b`) sont à vérifier sur la Libra H₂O.
- Le délai de 45 s ne change pas (l'obtention du bail sur le partage de connexion a déjà été lente).
- La radio allumée pour une synchro suit la règle commune : éteinte après `wifi-idle-off`, ou en veille.

### La pause (positions `"on-demand"` et `"always"`)

- En `"always"`, une synchro automatique qui trouve la radio allumée mais pas connectée (aucun réseau
  connu) attend la connexion comme en `"on-demand"`, et la pause s'applique de la même façon
  *(choix de conception : sinon chaque fermeture d'article attendrait 45 s)*.
- Après un échec « pas de réseau » au bout de l'attente, les synchros automatiques sont en pause : plus
  de tentative, et donc plus de radio allumée, jusqu'à :
  - une synchro manuelle (qui lève la pause avant de partir) ;
  - un passage à « connectée » de la radio pour une autre raison (Wikipédia, passage en `"always"`),
    qui lève la pause et lance une synchro ;
  - tout changement de position : la pause est levée ; vers `"on-demand"` ou `"always"`, une synchro
    est lancée ; vers `"off"`, rien n'est lancé, la ligne d'état affiche `Wi-Fi éteint · 3 en attente`
    et le menu redit « Synchroniser » (en `"off"`, il n'y a pas de pause : les synchros automatiques
    n'allument jamais la radio) ;
  - un redémarrage de Plato (la pause n'est pas enregistrée).
- Les autres échecs (serveur injoignable, jeton refusé) ne mettent pas en pause.
- La mise en veille interrompt l'attente de la radio sans mettre en pause ; rien n'est relancé au
  réveil, la prochaine synchro automatique part normalement.
- Pas de minuteur de reprise.

### Ligne d'état et menu de la ligne d'état

La ligne d'état (moitié gauche de la barre du bas, environ 25 caractères) :

| Situation | Texte |
|---|---|
| Synchro en cours | `Synchronisation…`, après 10 s `Synchronisation… 14 s` |
| Attente de la radio | `Connexion au Wi-Fi…`, après 10 s `Connexion au Wi-Fi… 12 s` |
| Téléchargement | `Téléchargement 3/12` (inchangé) |
| Pause | `En pause · 3 en attente` |
| Synchro auto en `"off"` sans réseau | `Wi-Fi éteint · 3 en attente` |
| Hors ligne après une synchro manuelle en `"off"` | `Hors ligne · 3 en attente` |
| Mise en veille pendant l'attente de la radio | `Interrompue · 3 en attente` |
| Autres | inchangés (`Synchronisé à 19 h 26`, `Serveur injoignable`, `Jeton refusé`, …) |

- Le compteur est mis à jour toutes les 2 s, jamais pendant le téléchargement, jamais après le statut
  final.
- « En attente » = états de lecture en file + liens à enregistrer (comme aujourd'hui).
- Pendant la pause, l'entrée « Synchroniser » du menu de la ligne d'état devient « Synchroniser et
  reprendre ».
- « Wi-Fi » s'écrit avec un trait d'union ASCII (la police n'a pas forcément U+2011).

### Log

Chaque synchro écrit dans `info.log` (`eprintln!`, comme le reste de Plato) une ligne horodatée en heure
locale au début et à la fin : déclencheur (auto / manuel), radio demandée ou non, durée, résultat et,
en cas d'échec, l'erreur. Exemple :

```
reader-hub: 2026-12-01 19:03:48 sync auto
reader-hub: 2026-12-01 19:04:33 sync auto: Offline after 45 s, Wi-Fi asked
```

Le gestionnaire Wi‑Fi écrit aussi une ligne à chaque allumage ou extinction, avec la raison (geste,
synchro auto, inactivité, veille, réglage).

## Phases

Une PR par phase, chacune utile seule :

1. **Synchro** : `HubError::NoNetwork`, requête d'abord, compteur, log. Sur le Wi‑Fi, la synchro garde
   le mécanisme actuel (`WantWifi`) en attendant la phase 2. Corrige déjà le retour depuis Nickel
   quand le réseau est là.
2. **Gestionnaire Wi‑Fi** : réglage à trois positions, extinction après inactivité,
   détection de la connexion par l'adresse IP, droits explicite / automatique, pause et ses libellés,
   sous-menu « Wi-Fi », passage de tous les usages de `settings.wifi` par le gestionnaire.
3. **Indicateur** : icônes, état réel et force du signal dans la barre du haut, toucher pour ouvrir le
   sous-menu.

## Laissé au constructeur

- Le découpage interne du gestionnaire et la façon dont la synchro apprend si elle peut allumer la
  radio (par exemple transmis avec la commande de synchro).
- L'intervalle de vérification de l'adresse IP et du signal (raisonnable : quelques secondes, et
  seulement radio allumée).
- Les seuils des trois niveaux de signal.
- Où calculer le temps écoulé de la synchro (la requête HTTP bloque le worker).
- Les tests : la logique de la synchro dans le worker avec ses doubles existants ; la logique du
  gestionnaire (positions, droits, inactivité) testable sans matériel, avec une
  horloge et des actions de radio injectées ; le reste vérifié dans l'émulateur (`tools/emu`) et sur
  la liseuse.
