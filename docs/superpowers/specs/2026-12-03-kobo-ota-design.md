# reader-kobo : mises à jour par le Wi-Fi, via reader-hub

Date : 2026-12-03. Statut : Gabriel a autorisé l'implémentation sans attendre la relecture du plan (2026-12-03). Plan :
`docs/plans/2026-12-03-kobo-ota.md`.

## Pourquoi

Mettre à jour reader-kobo sur les liseuses sans câble USB, comme la X4 Pro avec reader-xteink.
Aujourd'hui, chaque version se construit à la main (`tools/kobo-build.sh`), puis se copie par USB
dans `.adds/reader-kobo/` sur chaque liseuse. Il y a deux liseuses, la Libra Colour (modèle 390) et
la Libra H₂O (modèle 384), et elles prennent du retard l'une sur l'autre : la H₂O tourne encore sur
`02fc072` (reader-hub, `docs/plans/ecosystem.md`).

Décisions de Gabriel (2026-12-03, transmises par le chef) :

- **Déclenchement** : manuel, avec en plus une vérification après chaque synchro qui affiche une
  pastille. L'installation est toujours confirmée à la main.
- **Source** : reader-hub sert de pont vers les releases GitHub, comme pour la X4.
- **Sécurité** : SHA-256 et TLS, pas de signature. « On fait comme la X4 pour l'instant. »

## Objectifs

- **Releases de reader-kobo** : quand on pousse un tag `kobo-AAAA.M.N`, la CI GitHub construit le
  paquet et publie une release avec le paquet et `SHA256SUMS`.
- **Le pont de reader-hub sert aussi la Kobo** : la même API qu'aujourd'hui (`/api/v1/firmware/latest?board=`,
  puis `/api/v1/firmware/{sha256}`), avec `board=kobo`, depuis le dépôt `Crocmagnon/reader-kobo`.
- **Sur la liseuse** :
  - une entrée « Mises à jour » dans le menu de la ligne d'état, à côté de « Synchroniser » ;
  - après chaque synchro réussie, une vérification silencieuse. Si une version plus récente
    existe, la ligne d'état le signale et l'entrée du menu devient « Mettre à jour (2026.12.3) » ;
  - une confirmation qui montre la version installée, la nouvelle version et la taille. Ensuite le
    téléchargement avec sa progression, la vérification du SHA-256, puis le redémarrage de Plato ;
  - les réglages (`Settings.toml`), les journaux et les fichiers de l'utilisateur sont gardés.
- **Retour arrière automatique** : si la nouvelle version ne peint pas son premier écran,
  l'ancienne revient toute seule.
- **La version installée est visible** : dans le menu « À propos », et dans le `User-Agent` envoyé
  à reader-hub, qui la journalise.

## Non-objectifs

- Installer sans confirmation, en tâche de fond ou au réveil.
- Des canaux de diffusion (bêta, RC) ou un déploiement progressif : deux liseuses, un utilisateur.
- Revenir en arrière par le Wi-Fi vers une version plus ancienne. Le retour à la version précédente
  se fait à la main, par USB (voir « Retour arrière »).
- Mettre à jour Nickel, le firmware Kobo, NickelMenu ou `KoboRoot.tgz`. Seul le dossier
  `.adds/reader-kobo/` change.
- Mettre à jour les liseuses qui ne passent pas par reader-hub (sans section `[reader-hub]`).
- Mettre à jour Plato pour les autres utilisateurs de Plato : le paquet est celui de reader-kobo.

## Anti-objectifs

- **Une liseuse qui ne démarre plus reader-kobo.** Une coupure de courant, un Wi-Fi qui tombe, un
  téléchargement tronqué, un paquet corrompu ou une version qui plante au démarrage doivent laisser
  une version qui marche. Dans le pire cas, Nickel reste toujours là : reader-kobo est lancé par
  NickelMenu, il ne remplace pas le démarrage de la liseuse.
- **Installer un paquet que personne n'a vérifié** : des octets différents de ceux que la CI a
  construits.
- **Perdre les réglages ou les données** : `Settings.toml`, le jeton reader-hub, les CSS et claviers
  de l'utilisateur, les dictionnaires, `info.log`.
- **Installer Plato amont ou thataboy par erreur** : le pont ne lit que les releases de
  `Crocmagnon/reader-kobo` qui ont le préfixe `kobo-`.
- **Une mise à jour pendant une synchro**, ou une synchro qui écrit pendant que le dossier change.

## Contraintes

- **Lancement** : NickelMenu lance `/mnt/onboard/.adds/reader-kobo/plato.sh`
  (`contrib/nickelmenu-reader-hub`). Le chemin doit rester le même après une mise à jour.
- **Superviseur** : `contrib/plato.sh` finit par un `exec /bin/sh -c '…'`. Ce superviseur est donc
  en mémoire et il tourne depuis `/` : remplacer les fichiers de `.adds/reader-kobo/` ne le gêne
  pas. Il relance Plato quand `/tmp/plato_restart` existe (`ExitStatus::Restart`,
  `crates/plato/src/app.rs:1539`). Conséquence : c'est le superviseur de la version **déjà
  installée** qui applique la mise à jour. Le premier passage à une version qui sait se mettre à
  jour se fait donc à la main, par USB, une dernière fois.
- **Contenu du paquet** : les mises à jour récentes n'ont pas touché que le binaire. #52 a changé
  les icônes, #48 `plato.sh` et les scripts, #40 un script Wi-Fi, #33 les icônes. Le paquet est
  donc tout `dist/` (`dist.sh`) : binaire, `libs/`, `bin/`, `scripts/`, `icons/`, `css/`, `fonts/`,
  `hyphenation-patterns/`, `keyboard-layouts/`, `resources/`, `plato.sh`, `nickel.sh` et les
  autres scripts de `contrib/`. Taille estimée : de 20 à 30 Mo compressés. À mesurer en phase 1.
- **Fichiers de l'utilisateur** dans `.adds/reader-kobo/` : `Settings.toml`, `config.sh`,
  `info.log`, `archive.log`, `css/*-user.css` (sauf `epub-user.css`, livré),
  `keyboard-layouts/*-user.json` et `dictionaries/`. `dist.sh` exclut déjà les fichiers `*-user.*`
  du paquet. L'état reader-hub (`.reader-hub-state.json`) est dans la bibliothèque, il n'est pas
  concerné.
- **Partition** : `/mnt/onboard` est en FAT32 (vfat). Pas de lien symbolique, pas de droits
  d'exécution conservés. Un renommage n'y est **pas** atomique face à une coupure : vfat écrit la
  nouvelle entrée puis efface l'ancienne, à travers le cache d'écriture. Une coupure peut perdre le
  renommage ou laisser deux entrées sur le même contenu. D'où les `sync` après chaque étape et la
  règle de ne jamais supprimer un dossier pendant la bascule (voir « Bascule »). Il reste plusieurs
  Go de libre. Les liseuses gardent aussi, à la main, un `plato.prev` dans le dossier
  (`ecosystem.md`) : il sera recopié comme fichier de l'utilisateur, ce qui est sans gravité.
- **Côté liseuse** :
  - le client reader-hub est dans `crates/core/src/reader_hub/adapters/wire.rs` (reqwest bloquant,
    rustls). Son délai de 30 s couvre toute la requête, donc un téléchargement de 25 Mo a besoin de
    son propre client ;
  - `sha2` et `zip` sont déjà dans `Cargo.lock` ;
  - la version vient aujourd'hui de `CARGO_PKG_VERSION`, qui est la version de Plato amont (0.9.45,
    affichée dans « À propos », `crates/core/src/view/common.rs:317`).
- **Côté reader-hub** (`internal/domain/firmware/firmware.go`, `internal/adapters/config/config.go`,
  `internal/adapters/github/releases.go`) :
  - le pont est écrit pour xteink seulement : préfixe `xteink-`, nom d'asset `reader-xteink-%s-%s.bin`,
    un seul dépôt dans la configuration, assets plafonnés à 8 Mio ;
  - `Open` ne sert que les hashs proposés depuis le démarrage du processus (table `offered` en
    mémoire, défaut connu dans `ecosystem.md`) ;
  - la première vérification échoue pendant que reader-hub télécharge l'image (défaut connu, environ
    15 s pour la X4). Avec 25 Mo, ce sera plus long ;
  - le vhost public ne laisse passer que `/api/v1/*` et `/healthz` ;
  - la configuration de production est dans `Crocmagnon/nixos-config`
    (`hosts/srv-1/services/reader-hub.nix`).
- **CI** : reader-kobo n'a aucune CI. Le build demande :
  - la koxtoolchain `kobov4` (GCC 14, sysroot glibc 2.19), publiée en release par KOReader ;
  - la cible Rust `arm-unknown-linux-gnueabihf` et `patchelf` ;
  - les libs et `bin/`, `resources/`, `hyphenation-patterns/` de la release Plato 0.9.45
    (`download.sh`, `build.sh fast`) ;
  - MuPDF (`thirdparty/download.sh mupdf`, puis `mupdf_wrapper/build-kobo.sh`).

## Approches envisagées

### Source des mises à jour (Gabriel : reader-hub)

- **reader-hub en pont (choisi).** La liseuse ne parle qu'à reader-hub, avec le TLS et le jeton
  qu'elle utilise déjà. GitHub n'est contacté que par le serveur. Le pont vérifie `SHA256SUMS` une
  fois et garde le paquet en cache. C'est le même protocole que pour la X4.
- GitHub en direct depuis la liseuse : rien à changer dans reader-hub, mais la liseuse dépendrait
  de l'API GitHub (limite de requêtes anonymes, redirections vers un CDN) et le chemin serait
  différent de celui de la X4.

### Qui remplace les fichiers et revient en arrière

- **Le superviseur de `plato.sh` (choisi).** Plato télécharge et prépare le nouveau dossier, puis
  quitte avec « redémarrer ». Le superviseur échange les dossiers avant de relancer Plato. Il
  revient en arrière si la nouvelle version quitte avant d'avoir peint son premier écran. C'est le
  seul processus qui survit à un Plato qui plante.
- Plato remplace ses propres fichiers puis redémarre : simple, mais personne ne peut revenir en
  arrière si la nouvelle version plante au lancement.
- Un `KoboRoot.tgz` appliqué par Nickel au redémarrage : c'est le mécanisme de Kobo pour le
  système, pas pour `.adds/`. Il faudrait redémarrer la liseuse, et il n'offre pas de retour
  arrière.

### Contenu du paquet

- **Tout `dist/` (choisi).** Ce que la CI construit est exactement ce qui est installé. Les icônes,
  les scripts et `plato.sh` suivent le binaire.
- Le binaire seul : environ 10 Mo de moins à télécharger, mais les icônes et les scripts
  divergeraient en silence (#52, #48, #40).

### Généraliser le pont de reader-hub

- **Une source par board dans la configuration (choisi).** `firmware` devient une table board →
  `{repo, tag_prefix, asset, max_size}`. Par exemple, `x4pro` → `reader-xteink`, `xteink-`,
  `reader-xteink-{version}-{board}.bin`, 8 Mio, et `kobo` → `reader-kobo`, `kobo-`,
  `reader-kobo-{version}-{board}.zip`, 64 Mio. Un service par source, avec la même API et le même
  cache par hash.
- Garder le format xteink et ajouter un bloc `kobo_firmware` : moins de changements, mais le code
  et la configuration seraient dupliqués.

## Conception

### Versions et releases (reader-kobo)

- **Version** : `AAAA.M.N`, comme la X4, sous le tag `kobo-AAAA.M.N`. Elle ne remplace pas la
  version de Plato : la CI la passe au build (`READER_KOBO_VERSION`, lue par `option_env!`).
  « À propos » affiche « reader-kobo 2026.12.1 — fork de Plato 0.9.45 ». Un build local sans cette
  variable s'appelle `dev`.
- **Comparaison** (côté liseuse, comme `isNewerVersion` de la X4) : trois entiers. La même version
  n'est jamais plus récente. Une version installée qui ne se lit pas (`dev`) compte comme 0.0.0 :
  un build local se voit donc proposer la dernière release. Cette proposition reste confirmée à la
  main, et la confirmation affiche « dev ».
- **Workflow** `.github/workflows/reader-kobo-release.yml`, calqué sur
  `reader-xteink-release.yml` :
  - déclenché par un tag `kobo-*` présent sur `origin/main`, ou à la main en essai, ce qui ne laisse
    qu'un brouillon ;
  - vérifie que la version est plus grande que la dernière release ;
  - construit avec un jeton en lecture seule. Seul le job de publication peut écrire ;
  - épingle ses entrées par leur SHA-256 : la koxtoolchain `2026.08` (`kobov4.tar.zst`, celle
    du build local, `42baff34…`), la release Plato `0.9.45` (`plato-0.9.45.zip`, `d89b828f…`), et
    Rust `1.99.1` ;
  - vérifie le binaire : ARM EABI5 hard-float, GLIBC ≤ 2.18, bibliothèques `NEEDED` présentes,
    `.note.ABI-tag` retiré, version présente dans les chaînes du binaire ;
  - publie `reader-kobo-<version>-kobo.zip` et `SHA256SUMS`. Les releases ne se modifient pas :
    une release ratée se corrige par N+1.
- **Paquet** : le zip de `dist/` plus un fichier `MANIFEST` qui donne, pour chaque fichier livré,
  son SHA-256 et son chemin (au format de `sha256sum`). Il sert à deux choses : vérifier chaque
  fichier après l'extraction, et trier les fichiers de l'utilisateur (voir plus bas). Les droits
  d'exécution n'ont pas besoin d'y être : FAT32 ne les garde pas.

### Le pont de reader-hub

- Configuration :

  ```json
  "firmware": {
    "x4pro": {"repo": "Crocmagnon/reader-xteink", "tag_prefix": "xteink-",
              "asset": "reader-xteink-{version}-{board}.bin"},
    "kobo":  {"repo": "Crocmagnon/reader-kobo", "tag_prefix": "kobo-",
              "asset": "reader-kobo-{version}-{board}.zip", "max_size": "64MiB"}
  }
  ```

  L'ancien format, un objet `{repo, cache_dir, api_url}`, est encore lu : il équivaut à la source
  `x4pro` d'aujourd'hui. On évite ainsi un déploiement synchronisé avec nixos-config. `cache_dir` et
  `api_url` restent communs.
- **Routage** : le board de la requête choisit la source. Un board inconnu reçoit 404, comme
  aujourd'hui quand rien n'est configuré.
- **La table `offered` survit au redémarrage** : `Open` sert tout fichier présent dans le cache. Le
  cache est adressé par le contenu (`Put` range sous le hash calculé) et n'est rempli que par le
  pont, après vérification : inutile de revérifier. Cela corrige le défaut connu.
- **Préparation** : pendant que reader-hub télécharge un paquet, `latest` répond 503 avec un
  `Retry-After`, au lieu de faire attendre la liseuse. La liseuse affiche « reader-hub prépare la
  mise à jour, réessaie dans une minute ». La vérification après synchro se tait et réessaiera à
  la synchro suivante. Le téléchargement continue, détaché de la requête, avec un délai porté à
  15 min pour 64 Mio. La X4 traite ce 503 comme une erreur générique (« réessaie »), ce qui suffit.
- Le `User-Agent` journalisé (`reader-kobo/2026.12.1 (Kobo 390)`) suffit pour savoir quelle version
  tourne. Afficher la version dans l'interface web n'est pas dans ce périmètre.

### Sur la liseuse

- **Vérification** : `GET /api/v1/firmware/latest?board=kobo`, faite par le worker reader-hub
  (`crates/core/src/reader_hub/worker.rs`) :
  - après chaque synchro réussie, au plus une fois par heure ;
  - et sur demande, depuis le menu.
  
  L'offre est lue strictement : `version`, `board == "kobo"`, `size > 0`, `sha256` de 64 caractères
  hexadécimaux. Les codes HTTP donnent :
  - 404 : pas de mise à jour ;
  - 401 ou 403 : jeton refusé, comme pour la synchro ;
  - 503 : en préparation.
- **Pastille** : quand une version plus récente est connue, la ligne d'état ajoute « · màj
  2026.12.3 » au texte reader-hub. L'entrée du menu devient « Mettre à jour (2026.12.3) ». Une
  notification s'affiche une seule fois par version.
- **Installation**, toujours depuis le menu et après confirmation (version installée → nouvelle,
  taille) :
  1. Le worker attend la fin de la synchro en cours et n'en lance pas d'autre jusqu'au redémarrage.
  2. Il nettoie ce qu'une installation précédente a laissé : `reader-kobo.update/`,
     `reader-kobo.new/` partiel, `reader-kobo.bad/`, et l'ancien `reader-kobo.prev/` (la version
     installée est validée, sinon on ne serait pas là). Puis `sync`. Aucun dossier n'est donc
     supprimé pendant la bascule.
  3. Il télécharge `GET /api/v1/firmware/{sha256}` dans `/mnt/onboard/.adds/reader-kobo.update/package.zip`.
     Il calcule le SHA-256 au fil de l'eau et affiche la progression dans la ligne d'état. Le
     client HTTP a son propre délai, par blocs. La reprise par `Range` est faite si elle est
     simple, sinon le téléchargement repart de zéro.
  4. Il vérifie la taille et le SHA-256 par rapport à l'offre. En cas d'écart, il supprime le
     fichier et affiche « Fichier corrompu ».
  5. Il décompresse dans `.adds/reader-kobo.new/`, puis vérifie chaque fichier contre le
     `MANIFEST` (SHA-256), et que `plato` est un ELF ARM. Il supprime ensuite
     `reader-kobo.update/`.
  6. Il recopie les fichiers de l'utilisateur de l'ancien dossier vers le nouveau : tout fichier de
     l'ancien dossier qui n'est pas dans le `MANIFEST` de l'ancien paquet. Si l'ancien dossier n'a
     pas de manifeste (installé à la main), on prend ce qui n'est pas dans le `MANIFEST` du nouveau.
     `MANIFEST` et `.update` ne sont jamais recopiés. Les `dictionaries/` sont recopiés, donc en
     double dans `.prev` jusqu'à la mise à jour suivante. `Settings.toml`, `info.log` et
     `archive.log` sont recopiés plus tard par le superviseur (étape 2 de la bascule) : Plato les
     écrit encore en quittant.
  7. `sync`, puis il écrit `.adds/reader-kobo.new/.update` (version, ancienne version, état
     `pending`), puis `sync` à nouveau : `.update` n'atteint le disque qu'après les fichiers.
  8. Il enregistre les réglages et quitte avec `ExitStatus::Restart`. Le livre en cours rouvre au
     redémarrage si `resume-reading` est actif.
- **Bascule par le superviseur** (`contrib/plato.sh`). Avant chaque lancement de Plato, si
  `.adds/reader-kobo.new/.update` existe :
  1. Il vérifie l'état de départ : `reader-kobo` existe, `reader-kobo.prev` n'existe pas. Sinon il
     n'échange rien, l'écrit dans `info.log` et lance la version en place. Chaque étape suivante
     vérifie son code de retour et que sa cible n'existait pas : `mv a b` vers un `b` existant
     déplacerait `a` *dans* `b`, et `mv -T` n'est pas sûr d'exister dans le busybox de la Kobo.
  2. Il recopie `Settings.toml`, `info.log` et `archive.log` de `reader-kobo` vers
     `reader-kobo.new`, puis `sync`.
  3. Il renomme `reader-kobo` en `reader-kobo.prev`, `sync`, puis `reader-kobo.new` en
     `reader-kobo`, `sync`.
  4. Il écrit la bascule dans `info.log`.

  Si le courant coupe entre les deux renommages, le chemin `reader-kobo` n'existe plus et
  `plato.sh` ne peut plus être lancé. C'est pour cela que l'entrée NickelMenu lance un petit
  lanceur qui répare d'abord (voir plus bas). Une coupure *pendant* un renommage peut, en vfat,
  laisser deux entrées sur le même contenu. Ce cas n'est pas réparé automatiquement : Nickel
  reste utilisable et l'USB permet de réparer. Comme aucun dossier n'est supprimé pendant la
  bascule, aucune donnée n'est perdue.
- **Validation** : la nouvelle version passe `.update` à l'état `ok`, puis fait un `sync`, 30 s
  après avoir peint son premier écran (accueil ou livre rouvert). C'est `markFirmwareValid` de la
  X4, avec un délai qui couvre aussi la première synchro automatique. Une sortie volontaire
  pendant ces 30 s (Quitter, Redémarrer, Partager par USB, Éteindre, Redémarrer la liseuse) et la
  mise en veille valident tout de suite, comme la X4 avant son sommeil profond : seul un plantage
  déclenche le retour arrière. Une version qui plante plus tard est validée quand même, comme sur
  la X4 : il reste le retour arrière manuel.
- **Retour arrière automatique** : si Plato quitte alors que `.update` est encore `pending`, le
  superviseur fait l'échange inverse. Cela couvre les plantages, les signaux et tous les codes de
  sortie. Le test se fait **avant** le `[ -e /tmp/plato_restart ] || break` de la boucle, et se
  termine par un `continue` qui relance l'ancienne version.
  1. Il renomme `reader-kobo` en `reader-kobo.bad`, puis `reader-kobo.prev` en `reader-kobo`, avec
     les mêmes vérifications et les mêmes `sync`.
  2. Il écrit la version refusée dans `reader-kobo/.update-refused`. C'est un fichier de
     l'utilisateur (absent du `MANIFEST`) : il survit aux redémarrages et aux mises à jour.
  3. Il écrit `info.log` et relance l'ancienne version. Celle-ci affiche « Mise à jour 2026.12.3
     annulée : elle n'a pas démarré », et ne propose plus cette version, ni par la pastille ni par
     le menu, tant qu'une plus récente n'est pas sortie.
- **Le `plato.sh` de la nouvelle version** n'est pas lancé pendant l'essai : le superviseur en
  mémoire est celui de l'ancienne version, qui lance directement le binaire. Pour qu'un
  `plato.sh` cassé ne bloque pas le lancement suivant, le lanceur vérifie sa syntaxe (`sh -n`) et
  revient sur `.prev` si elle est fausse. Les tests shell de `contrib/tests/` couvrent son
  comportement dans la CI. Une erreur que ni l'un ni l'autre ne voit demande l'USB.
- **Un contrat permanent** : le superviseur de la version N bascule vers N+1, et annule N+1 si
  besoin. Les noms `reader-kobo.new`, `.prev`, `.bad`, `.update`, `.update-refused`, le
  `MANIFEST`, ainsi que le format et les états de `.update`, ne peuvent donc plus changer sans
  rester compatibles avec les versions déjà installées.
- **Lanceur de réparation** : l'entrée NickelMenu change pour
  `exec /bin/sh /mnt/onboard/.adds/reader-kobo-launch.sh`. Ce lanceur, minuscule, n'est jamais
  remplacé par une mise à jour :
  - si `reader-kobo` manque et que `reader-kobo.prev` existe, il remet `.prev` en place : une
    coupure entre les deux renommages d'une bascule ou d'un retour arrière ;
  - si `reader-kobo/.update` est `pending` au lancement, la liseuse a redémarré pendant l'essai :
    il revient en arrière, comme le superviseur ;
  - si `sh -n reader-kobo/plato.sh` échoue et que `.prev` existe, il revient en arrière ;
  - chaque fois qu'il remet `.prev` en place, il écrit `.update-refused` avec la version
    abandonnée, lue dans le `.update` de `reader-kobo.bad` ou de l'ancien `reader-kobo`. Ainsi la
    pastille ne la repropose pas, quel que soit le chemin du retour arrière ;
  - sans `.prev` (après un retour arrière manuel, par exemple), il ne répare rien, l'écrit dans
    `info.log` et lance quand même ;
  - ensuite il fait `exec` sur `reader-kobo/plato.sh`.

  Il est installé une fois, par USB, avec la version qui apporte la mise à jour automatique.
- **Batterie** : pas de seuil avant l'installation, comme pour la X4 (`arbitrages.md` de
  reader-hub). Le téléchargement se fait par le Wi-Fi déjà utilisé par la synchro, et la bascule
  dure quelques secondes.
- **Retour arrière manuel** : par USB, renommer `reader-kobo` en `reader-kobo.bad` puis
  `reader-kobo.prev` en `reader-kobo` (procédure dans le README). Il n'y a pas d'entrée de menu
  pour cela.
- **Journal** : `info.log` reçoit les vérifications (version proposée, ou raison de l'échec), le
  début et la fin du téléchargement (taille, durée), l'écart de SHA-256, la bascule, la validation
  et le retour arrière. C'est la première chose à lire si une mise à jour se passe mal.

### Sécurité (Gabriel : SHA-256 et TLS, comme la X4)

Ce qui est couvert :

- un paquet modifié en route ou tronqué : le TLS vers reader-hub et le SHA-256 de l'offre ;
- un paquet corrompu sur le disque de reader-hub : il est vérifié contre `SHA256SUMS` avant
  d'être servi ;
- un paquet pour un autre appareil ou d'un autre dépôt : le board, le préfixe de tag et le dépôt
  sont fixés dans la configuration.

Ce qui ne l'est pas, comme pour la X4 : un compte GitHub compromis, ou un reader-hub compromis,
peuvent publier un paquet malveillant avec un `SHA256SUMS` cohérent. Une signature ed25519 du
paquet coûterait peu sur la Kobo, contrairement à l'ESP32 : une petite crate, une clé publique
compilée dans le binaire. C'est une évolution possible plus tard. Elle n'est pas dans ce périmètre.

## Ce qui reste au constructeur

- Les noms exacts des types et des fonctions, la disposition du code dans `reader_hub/`.
- La reprise `Range` du téléchargement, si elle reste simple.
- Le texte exact des messages, en français, dans le ton des messages existants.
- Le délai et la cadence exacts de la vérification après synchro (au plus une par heure proposé).

## Vérification

- **reader-hub** :
  - tests de domaine (deux sources, ancien format de configuration, 503 en préparation, `Open`
    après redémarrage) ;
  - essai sur la pile locale (`dev/stack`) avec une fausse release ;
  - en production, la X4 doit toujours se voir proposer sa version.
- **CI** : un essai à la main (brouillon), puis un vrai tag. Le paquet de la CI est comparé à un
  build local : même liste de fichiers, binaire qui démarre dans l'émulateur.
- **Liseuse** :
  - dans l'émulateur (`tools/emu`) contre la pile locale : vérification, pastille, téléchargement,
    écart de SHA-256 ;
  - la bascule et le retour arrière de `plato.sh` et du lanceur sont testés en shell sur un faux
    dossier, comme `contrib/tests/test_restart.py` ;
  - puis sur la Libra Colour et la H₂O par Gabriel :
    - une vraie mise à jour, et une version qui plante exprès au démarrage (variable de build de
      test) ;
    - une coupure du Wi-Fi pendant le téléchargement ;
    - un redémarrage forcé pendant l'essai.
