<p align="center"><img src="artifacts/icone.png" width="112" alt="Icône de Razer-Rust"></p>

# Razer-Rust

**Contrôle léger de vos périphériques Razer, sans Synapse.** Interface sombre néon verte, en français, pensée pour être simple : tout ce qui compte tient dans une seule fenêtre.

![Aperçu — souris](artifacts/ui-mouse.png)

## Ce que fait Razer-Rust

| Appareil | Réglages |
|---|---|
| **Razer Basilisk V3 X HyperSpeed** (souris sans fil, PID `00B9`) | Batterie et état de charge, **alerte batterie faible** (éclairage rouge clignotant, notification Windows et message dans l'application), **calculateur de piles rechargeables**, sensibilité DPI et **étages DPI** (dans l'onglet Sensibilité), taux de sondage, éclairage RGB (Fixe, Respiration, Spectre, Vague, Réactif, Éteint), boutons (couche normale et couche HyperShift), gâchette multifonction du pouce, **raccourcis sur appui long** (boutons 3, 4 et 5 : action multimédia ou macro), luminosité |
| **Écran de recherche de connexion** | Sans aucun appareil Razer détecté, la fenêtre n'affiche ni souris ni clavier : seulement la **recherche de connexion** (brancher, allumer, laisser faire), un bouton « Rechercher maintenant » et la liste des appareils pris en charge. Dès qu'un appareil Razer est reconnu, sa page s'ouvre toute seule ; quand il n'y en a plus, la recherche revient |
| **Razer Huntsman Mini** (clavier 60 %, PID `0257`) | Éclairage RGB (6 effets), couleur, vitesse, luminosité, **Réactif logiciel** avec aperçu en direct, **Snap Tap logiciel**, **profils RGB par jeu**, profils |
| **Snap Tap** | Dernier appui prioritaire entre **les touches au choix** (deux par défaut : les positions physiques **A / D** du clavier, affichées Q / D en AZERTY ; jusqu'à **8 touches**) ; si une autre touche surveillée est toujours tenue quand on relâche la touche prioritaire, la plus récente **reprend la main automatiquement** |
| **Profils RGB par jeu** | Une **couleur par touche**, peinte à la main sur un mini-clavier, affichée automatiquement sur le clavier quand le jeu associé (par nom d'exécutable ou par dossier, bouton « Parcourir… ») est au premier plan ; il passe avant le réactif logiciel, et l'effet d'éclairage choisi revient quand on le quitte |
| **Macros** | Enregistrement d'une suite de touches avec ses délais, lecture fidèle depuis l'application ou par un **raccourci global F6–F12** |
| **Sauvegarde** | Export de **toutes les données** de Razer-Rust dans **un seul fichier** `.json` (profils des appareils, réglages remis après une veille, calculateur de piles, appui long, profils RGB par jeu, macros) puis import sur un autre ordinateur, avec aperçu et confirmation avant de remplacer quoi que ce soit |
| **Produits Razer détectés** | Tout autre produit Razer branché est reconnu automatiquement et listé avec un **schéma vectoriel générique** |
| **Profils** | Enregistrement des réglages complets de chaque appareil, application en un clic, ré-application automatique du dernier profil au démarrage |
| **Veille, réveil et démarrage** | Un ordinateur qui sort de veille (ou d'hibernation), qui vient d'être complètement éteint puis rallumé, une souris sans fil qui se rendort puis répond de nouveau : les réglages appliqués à chaque appareil (éclairage, luminosité, DPI et étages, taux de sondage, boutons) sont **remis automatiquement en quelques secondes**, sans rien rouvrir ni cliquer. L'éclairage RGB, oublié par le clavier et la souris quand ils sont hors tension, revient ainsi à chaque allumage (voir « Vos données » ci-dessous) |
| **Arrière-plan** | La croix de la fenêtre **détruit toute l'interface** (fenêtre, moteur graphique, textures) et Razer-Rust continue seul près de l'horloge, sans processeur ni mémoire gaspillés : réactif, Snap Tap, macros et profils RGB par jeu restent actifs ; clic sur l'icône pour rouvrir, clic droit pour quitter |
| **Mises à jour** | Vérification automatique au démarrage (et à tout moment depuis la barre latérale), installation en un clic depuis l'application |

### Vos appareils en image

- La carte **VOTRE SOURIS** affiche la **photo réelle** de la Basilisk V3 X HyperSpeed, détourée, avec 8 repères numérotés interactifs : survolez un repère (ou un réglage plus bas) pour voir la zone correspondante s'allumer.
- La carte **VOTRE CLAVIER** affiche la **photo réelle** du Huntsman Mini, avec les **lettres de la disposition réelle de votre PC** (AZERTY, QWERTY, QWERTZ…) superposées aux touches et, quand un éclairage ou le réactif est actif, l'**aperçu en direct** de ce qui est envoyé au clavier.
- Les photos sont **intégrées à l'exécutable** : aucune image externe, aucun téléchargement, aucun dossier `assets` à transporter.
- Pour un autre produit Razer (PID inconnu), l'application dessine un **schéma vectoriel générique** (souris, clavier ou autre) au lieu d'une photo.

![Aperçu — clavier, réactif et Snap Tap](artifacts/ui-keyboard.png)

### Batterie et piles rechargeables (souris)

La Basilisk V3 X HyperSpeed indique son niveau de batterie en pourcentage, mais ce calcul est fait par son firmware pour des **piles alcalines** (1,5 V). Avec des **piles rechargeables** (NiMH, 1,2 V), la tension remonte dès que la souris se repose : le pourcentage affiché peut alors bondir dans les deux sens (par exemple 40 % → 85 % → 35 %). Razer-Rust ne peut pas lire la tension brute ni corriger le calcul du firmware, mais il filtre ces aberrations :

- une **petite baisse** (3 points ou moins) est affichée tout de suite : la jauge descend normalement ;
- une **hausse** ou une **grosse baisse isolée** n'est affichée que si la lecture suivante la confirme (à 1 point près) ; sinon la valeur précédente est conservée ;
- en charge, la valeur est reprise telle quelle (elle monte vraiment) ;
- si une lecture échoue (souris sans fil endormie), la **dernière valeur connue** reste affichée au lieu de « Lecture impossible ». La batterie est lue en dernier, une fois la souris réveillée par les autres commandes, et une lecture ratée est retentée une fois.

**Calculateur de piles rechargeables** : comme la jauge de la souris est approximative avec des piles NiMH, la carte Batterie propose aussi une estimation par le temps d'utilisation. Indiquez la **capacité de vos piles** (mAh) : Razer-Rust en déduit l'**autonomie estimée** d'une charge complète (2000 mAh ≈ 450 h sur cette souris, sur la base d'une consommation moyenne supposée d'environ 4,4 mA — l'autonomie réelle varie avec le taux de sondage et l'éclairage), puis compte le temps où la souris est connectée et l'application ouverte et affiche le **pourcentage restant estimé**, le temps utilisé et le temps restant. Le bouton **« J'ai changé les piles »** remet le compteur à zéro. C'est une estimation indépendante de la jauge de la souris, pas une mesure de tension : le temps passé application fermée ou souris éteinte n'est pas compté. Les réglages et le compteur sont conservés dans `%APPDATA%\RazerRust\piles.json`.

**Alerte batterie faible** : dès que le niveau affiché passe à **20 % ou moins** (hors charge), Razer-Rust prévient de trois façons : une **notification Windows** près de l'horloge (un clic dessus rouvre la fenêtre), un **message dans l'application** (pastille rouge dans l'en-tête et encart dans la carte Batterie) et un **éclairage d'alerte** : la souris clignote en rouge (respiration rouge lente). L'effet d'éclairage choisi par l'utilisateur est remis dès que la batterie remonte à **25 % ou plus**, ou dès que la souris est en charge. Si vous choisissez vous-même un autre éclairage pendant l'alerte, votre choix est respecté et l'alerte ne revient qu'après être repassée par le seuil de retour à la normale.

### Raccourcis sur appui long (souris)

En plus de l'action normale d'un bouton (un appui court), la souris peut lancer un **raccourci quand on garde le bouton enfoncé** plus longtemps que le seuil choisi. Dans la carte **Appui long** de la page souris :

- **Durée d'appui qui déclenche** : 450 ms par défaut, de 150 à 2000 ms (un glissement du curseur ne déclenche rien tant qu'on n'a pas relâché).
- **Boutons 3 (clic molette), 4 (pouce arrière) et 5 (pouce avant)** : chacun peut recevoir une action multimédia (piste suivante, piste précédente, lecture / pause, arrêter la musique, sourdine, volume + ou −) ou une **macro enregistrée** (rejouée en entier au moment où le seuil est atteint). « Aucun (appui normal) » désactive le raccourci du bouton.
- Une fois le raccourci déclenché, relâcher le bouton ne produit **pas** de clic normal en plus ; un appui plus court que le seuil rejoue simplement l'action normale du bouton.
- Les raccourcis sont **actifs tant que Razer-Rust est ouvert** (la fenêtre peut être repliée près de l'horloge) et sont enregistrés dans `%APPDATA%\RazerRust\mouse_hold.json`. Le crochet souris bas niveau (`WH_MOUSE_LL`) n'est **installé que si au moins un bouton (3, 4 ou 5) a un raccourci** : sans raccourci, la souris n'est pas observée du tout par Razer-Rust. Même quand des raccourcis existent, seuls les boutons liés sont traités : le clic gauche et le clic droit, la molette, les boutons non liés et les clics simulés par d'autres programmes traversent le crochet sans verrou ni attente, comme s'il n'y était pas.

### Réactif logiciel (clavier)

Chaque appui allume la touche pressée d'une couleur vive. La **montée est progressive** : un appui donne environ **24 %** de luminosité, il faut **4 à 5 appuis rapides** (ou une touche tenue un moment) pour atteindre 100 %. La touche chaude **diffuse alors sa couleur sur les touches voisines comme une heatmap** (propagation croissante jusqu'à deux touches de distance), puis tout s'éteint en douceur. La frappe n'est jamais bloquée ni modifiée : le clavier est simplement éclairé par l'application, et le rendu est envoyé au clavier **uniquement quand l'image change** (aucune écriture au repos).

- **Réaction immédiate** : pendant que le réactif est actif, Razer-Rust n'interroge plus la souris (batterie, étages DPI) — ces lectures HID sont lentes quand la souris sans fil dort et retardaient l'affichage des touches. Elles reprennent normalement dès que le réactif est désactivé.

- **Couleurs aléatoires à chaque appui** (case cochée par défaut) : chaque touche frappée reçoit une nouvelle teinte, et le halo reprend la couleur de la touche.
- **Ou couleur fixe** : décochez la case puis choisissez une couleur (pastilles ou sélecteur).
- Réglages : **Vitesse** (Douce → Vive) et **Halo sur les voisines** (0 → 100 %).
- Les touches sont repérées par leur **code physique** (pas par la lettre imprimée) : le rendu est le même sur tous les claviers, et les lettres affichées dans le schéma sont celles de la disposition Windows de votre PC.
- Le réactif remplace l'effet d'éclairage choisi pendant son activation et le restaure quand on le désactive. **Un profil RGB de jeu au premier plan reste prioritaire** : le réactif continue de suivre les appuis en arrière-plan, mais n'éclaire le clavier qu'à la sortie du jeu, où il reprend tout seul. La carte **Réactif** l'indique alors en orange (« Profil RGB « … » affiché sur le clavier : il passe avant le réactif »). **Pour récupérer le réactif tout de suite, sans quitter le jeu** : cliquez sur **« Retirer »** sur la ligne du profil affiché (carte Profils RGB par jeu), ou décochez **« Activer les profils de jeu »** en tête de cette même carte ; le profil est retiré et le réactif reprend le clavier immédiatement. Les appuis sont lus par un crochet clavier Windows (`WH_KEYBOARD_LL`), actif uniquement pendant que Razer-Rust tourne (fenêtre ouverte, ou repliée près de l'horloge après un clic sur la croix).

### Snap Tap logiciel

Le Snap Tap rend la **dernière enfoncée des touches surveillées** immédiatement prioritaire : quand plusieurs sont tenues, relâcher la plus récente ne coupe plus le déplacement. Et si vous **gardez le doigt sur une autre touche** puis relâchez la plus récente, la plus récente des touches encore tenues **reprend aussitôt la main toute seule** : par exemple Q tenu, D appuyé puis relâché sans avoir lâché Q → Q se réenclenche immédiatement, sans avoir à le relâcher ni à le ré-appuyer.

- **Deux touches par défaut, jusqu'à huit** : par défaut les positions physiques A / D (affichées avec les lettres de votre clavier : Q / D en AZERTY, A / D en QWERTY). Cliquez sur une touche puis appuyez sur celle que vous voulez pour la remplacer (lettres, chiffres, Espace, Maj, Ctrl… ; Échap annule) ; **« + Ajouter une touche »** puis la prochaine touche enfoncée en surveille une de plus (**8 au maximum**) et **« × »** la retire. Une touche déjà utilisée par une autre position est ignorée ; un bouton remet les deux touches par défaut. Le choix vaut pour la session en cours.
- Le firmware du Huntsman Mini ne gère pas le Snap Tap : Razer-Rust l'**émule par logiciel** dans le même crochet clavier. Seules les touches choisies sont concernées et la frappe normale n'est pas modifiée ; le Snap Tap est désactivé à chaque démarrage.

### Profils RGB par jeu (clavier)

Razer-Rust peut colorer le clavier **touche par touche** selon le jeu au premier plan : par exemple, pour Valorant, les touches de déplacement (ZQSD) en rouge, la capacité (E) en jaune et les pings (X, C, V) en bleu.

- **Créer un profil** : cliquez sur **« Nouveau profil »**, donnez-lui un nom, puis peignez les touches sur le mini-clavier (clic ou glisser pour peindre avec la couleur choisie, clic droit ou **Gomme** pour retirer la couleur, **Tout effacer** pour repartir de zéro). Les touches non peintes restent éteintes. Jusqu'à 24 profils.
- **Associer le jeu** : cliquez sur **« Fenêtres ouvertes… »** et choisissez la fenêtre du jeu dans la liste, ou tapez le nom de l'exécutable (par exemple `cs2.exe`). Pour les jeux qui passent par un lanceur, cliquez sur **« Parcourir… »** et désignez l'exécutable du jeu : son dossier et son nom remplissent les champs **« Dossier du jeu »** et **« Jeu (exécutable) »**, et le profil s'affiche dès qu'un programme lancé depuis ce dossier (ou un sous-dossier) est au premier plan. Laisser les deux champs vides = profil appliqué seulement à la main.
- **Automatique** : quand la fenêtre du jeu associé est au premier plan, le profil s'affiche sur le clavier à la place de l'effet d'éclairage choisi ; l'effet revient dès que vous quittez le jeu. **Le profil du jeu passe avant le réactif logiciel** : si le réactif est activé, le profil reste affiché pendant le jeu et le réactif prend le relais tout seul dès que vous le quittez. Décochez « Changer automatiquement de profil… » pour ne garder que l'application manuelle (bouton **« Appliquer »**). Un autre effet choisi à la main pendant le jeu est respecté jusqu'à ce que le jeu au premier plan change.
- **Désactiver les profils de jeu (interrupteur général)** : décochez **« Activer les profils de jeu »** en haut de la carte pour tout mettre en pause d'un coup. Aucun profil n'est plus affiché, même quand un jeu associé est au premier plan : le profil en cours est retiré sur-le-champ et le **réactif logiciel** (ou l'effet d'éclairage choisi) reprend le clavier tout de suite, y compris en pleine partie. La pastille **« DÉSACTIVÉS »** le rappelle dans l'en-tête de la carte, les boutons « Appliquer » disparaissent, mais vos profils restent enregistrés. La coche est conservée d'un démarrage à l'autre ; recochez-la pour réactiver vos profils.
- **Retirer le profil affiché** : pendant qu'un profil est affiché sur le clavier (jeu au premier plan ou clic sur « Appliquer »), sa ligne porte la pastille **« AFFICHÉ »** et un bouton **« Retirer »** à la place d'« Appliquer ». Un clic le retire immédiatement et rend le clavier au réactif logiciel s'il est actif (sinon à l'effet d'éclairage choisi). Le retrait vaut pour le jeu en cours : son profil ne se réaffiche pas tant que vous restez dans ce jeu, mais revient au prochain lancement ou quand un autre jeu correspondant passe au premier plan.
- **Limite honnête** : Razer-Rust **ne lit pas les raccourcis des jeux** (chaque jeu a son propre format, souvent fermé) : les couleurs se peignent à la main, touche par touche. La détection se fait par le programme au premier plan (son nom ou son dossier) : un jeu qui tourne derrière une autre fenêtre active n'affiche pas son profil. Les profils sont enregistrés dans `%APPDATA%\RazerRust\rgb_profiles.json`.
### Macros

- Donnez un **nom** à la macro, choisissez éventuellement un **raccourci de lecture** (F6 à F12, ou « Sans raccourci »), puis cliquez sur **Commencer l'enregistrement**.
- Pendant l'enregistrement, les touches sont avalées : rien ne s'écrit dans les autres fenêtres. La souris reste utilisable pour cliquer sur « Arrêter » ou « Abandonner ».
- Garde-fous : **60 secondes** ou **600 événements** maximum (l'enregistrement s'arrête et s'enregistre tout seul).
- Une macro se rejoue d'un clic ou par son raccourci **où que vous soyez** (la touche du raccourci est réservée à la macro et n'est pas transmise à l'application active). Un raccourci n'appartient qu'à une seule macro.
- Les macros sont stockées dans `%APPDATA%\RazerRust\macros.json` (fichier lisible, une macro par entrée).

![Aperçu — macros](artifacts/macros.png)


### Écran de recherche de connexion

Au lancement, tant qu'aucun appareil Razer n'est détecté, la fenêtre ne montre **rien de l'installation d'origine** : ni la Basilisk, ni le Huntsman, ni leurs photos. À la place, un écran de **recherche de connexion** explique comment brancher un appareil (câble USB ou récepteur sans fil 2,4 GHz, puis l'allumer), rappelle les appareils pris en charge et propose « Rechercher maintenant ». La recherche est de toute façon automatique : dès qu'un appareil Razer est reconnu, sa page s'ouvre toute seule ; s'il n'y en a plus aucun, l'écran de recherche revient. « Macros », lui, fonctionne sur n'importe quel PC, avec ou sans matériel Razer.

### Produits Razer détectés

Tout produit Razer branché qui expose l'interface de contrôle (feature report de 91 octets) est **détecté automatiquement** : son type (souris, clavier, autre), son nom et les fonctions auxquelles il répond sont sondés une seule fois, puis il apparaît dans la barre latérale. Il reste utilisable avec un **schéma vectoriel générique** et les réglages reconnus (batterie, DPI et étages, taux de sondage, luminosité). Les modèles non détaillés n'ont ni photo ni plan des boutons : seules les fonctions réellement reconnues sont affichées.

## Installation

### Installateur (recommandé)

Téléchargez `razer-rust-<version>-setup.exe` dans la dernière [Release](../../releases/latest), lancez-le et suivez l'assistant. Il installe Razer-Rust dans `Program Files`, crée un raccourci dans le menu Démarrer (et sur le Bureau si vous cochez l'option) et ajoute un désinstalleur. Une installation existante de l'ancien nom « Razer Lite » est **mise à jour proprement** (même identifiant d'application, l'ancien `razer-lite.exe` est retiré).

### Version portable

Téléchargez `razer-rust-<version>-portable.zip`, décompressez-le où vous voulez et lancez `razer-rust.exe` (avec `icone.png` et `LISEZMOI.txt`). Aucune installation, aucune dépendance.

## Mise à jour depuis l'application

Tout se passe en bas de la barre latérale, sans quitter Razer-Rust :

- Au démarrage, Razer-Rust interroge en arrière-plan la dernière Release publiée sur ce dépôt (sans jamais bloquer l'interface).
- **À jour** : le pied de la barre affiche « À jour · vX.Y.Z » (la dernière version publiée). Le lien **« Vérifier à nouveau »** relance la vérification quand vous voulez.
- **Mise à jour disponible** : un encart « Mise à jour vX.Y.Z disponible » avec le bouton **« Installer maintenant »** remplace l'état « À jour ».
- **Installation** : « Installer maintenant » télécharge l'installateur (état « Téléchargement de la mise à jour… »), puis le lance **en mode silencieux** (état « Installation en cours… »). Razer-Rust se ferme alors **pour de bon** (même s'il était replié près de l'horloge) et l'installateur **remplace l'ancienne version sur place**, dans le même dossier et avec les mêmes raccourcis : il n'y a jamais deux versions côte à côte, et rien à désinstaller à la main. La nouvelle version est **relancée automatiquement** à la fin de l'installation, et l'installateur téléchargé est effacé.
  - Windows demande l'autorisation administrateur (fenêtre « Autoriser cette application à apporter des modifications ? ») : répondez **Oui**. C'est la seule action demandée.
  - Si vous répondez Non, l'installation est annulée, Razer-Rust reste ouvert et un message l'explique (l'encart « Installer maintenant » reste disponible pour réessayer).
  - Vous utilisez la version portable ? La mise à jour installe la version officielle dans `Program Files` (comme une installation classique) ; l'ancien dossier portable n'est plus utilisé et peut être supprimé.
- **En cas de problème** (hors ligne, téléchargement interrompu…) : un message court s'affiche avec le lien **« Réessayer »**. Une vérification automatique du démarrage qui échoue reste discrète : le lien « Vérifier les mises à jour » suffit.
- Une seule installation est mise à jour à la fois ; l'installateur précédent est supprimé du dossier de téléchargement.

En ligne de commande :

```powershell
razer-rust.exe --check-update            # affiche la dernière version publiée et si une mise à jour est disponible
razer-rust.exe --check-update --download # télécharge en plus le fichier dans %LOCALAPPDATA%\RazerRust\updates
```

## Arrière-plan et icône près de l'horloge

Razer-Rust se comporte comme les applications Razer : **fermer la fenêtre ne l'arrête pas**.

- **La croix de la fenêtre** replie Razer-Rust dans la **zone de notification** (l'icône Razer-Rust près de l'horloge, éventuellement derrière le chevron « Afficher les icônes cachées »). Pour rester léger, Razer-Rust **détruit alors entièrement l'interface** : la fenêtre, le moteur graphique (OpenGL), les polices et les textures sont libérés (la mémoire privée du processus retombe d'environ 95 Mo à une douzaine de Mo, et 0 % de processeur est consommé au repos). Seul le petit programme de fond continue : le **réactif**, le **Snap Tap**, les **macros** (y compris leurs raccourcis F6–F12), le compteur des piles et les **profils RGB par jeu** restent actifs. Une bulle d'information s'affiche au premier repli pour expliquer comment rouvrir ou quitter.
- **Rouvrir** : clic gauche (ou double-clic) sur l'icône, ou relance de `razer-rust.exe` (raccourci du menu Démarrer, du Bureau…). Une seule instance tourne à la fois : relancer l'exécutable réaffiche la fenêtre existante au premier plan. L'interface est **reconstruite à neuf** pour l'occasion et retrouve l'état de ce qui tourne en arrière-plan (mode réactif actif ou non, touches Snap Tap, réglages choisis) : rien n'est perdu.
- **Quitter pour de bon** : clic droit sur l'icône → **« Quitter Razer-Rust »** (ou « Ouvrir Razer-Rust » pour revenir à la fenêtre). L'icône disparaît, l'effet d'éclairage du clavier est remis si le réactif était actif et l'application s'arrête réellement.
- **Pendant un enregistrement de macro ou un téléchargement de mise à jour**, la croix est refusée : un message demande d'attendre la fin pour ne rien perdre.
- **Replis de sécurité** : si l'icône n'a pas pu être créée (cas très rare), la croix ferme normalement l'application ; pendant l'arrêt de Windows, elle se ferme aussi normalement au lieu de se replier.
- L'info-bulle de l'icône indique « Razer-Rust · cliquez pour rouvrir ».

## Commandes

| Commande | Rôle |
|---|---|
| `razer-rust.exe` | Interface graphique |
| `razer-rust.exe --probe` | Diagnostic en lecture seule dans la console : interfaces HID, mode, batterie, DPI, étages, taux de sondage, boutons, luminosité, emplacements des profils et macros |
| `razer-rust.exe --selftest` | Test de bout en bout du moteur (lectures puis écritures neutres) |
| `razer-rust.exe --check-update` | Vérifie la dernière Release GitHub (ajoutez `--download` pour récupérer le fichier) |

Variables d'environnement (les noms `RAZER_LITE_*` sont conservés pour la compatibilité) :

| Variable | Effet |
|---|---|
| `RAZER_LITE_SELECT=00b9` (ou `0257`, `macros`, `sauvegarde`) | Page affichée au démarrage |
| `RAZER_LITE_SCHEMA=1` | Force les schémas vectoriels à la place des photos |

## Vos données

| Contenu | Emplacement |
|---|---|
| Profils (un fichier JSON par appareil) | `%APPDATA%\RazerRust\profiles\<pid>.json` |
| Macros | `%APPDATA%\RazerRust\macros.json` |
| Calculateur de piles (réglages et temps d'utilisation) | `%APPDATA%\RazerRust\piles.json` |
| Profils RGB par jeu | `%APPDATA%\RazerRust\rgb_profiles.json` |
| Raccourcis sur appui long de la souris | `%APPDATA%\RazerRust\mouse_hold.json` |
| Réglages souhaités de chaque appareil (remis au démarrage et après une veille) | `%APPDATA%\RazerRust\settings.json` |
| Fichier de mise à jour téléchargé | `%LOCALAPPDATA%\RazerRust\updates` |

Au tout premier lancement, si `%APPDATA%\RazerRust` n'existe pas encore, le dossier de l'ancien nom (`%APPDATA%\RazerLite`) est repris automatiquement une seule fois. Les réglages matériels (DPI, éclairage, boutons, réactif, Snap Tap) restent dans l'appareil ; Razer-Rust enregistre les profils, les macros, le compteur des piles, les profils RGB par jeu, et les derniers réglages appliqués à chaque appareil dans `settings.json`. Pour tout emporter sur un autre ordinateur en une seule fois, utilisez la page **Sauvegarde** (voir ci-dessous).

### Exporter / importer ses réglages (page Sauvegarde)

La page **Sauvegarde** (barre latérale, sous « Macros ») rassemble dans **un seul fichier** tout ce que Razer-Rust enregistre sur cet ordinateur, puis sait le réinstaller sur un autre :

- **Exporter mes réglages…** : ouvre la boîte de dialogue Windows « Enregistrer sous » et propose un nom comme `razer-rust-sauvegarde-AAAAMMJJ.json`. La page affiche d'abord ce qui sera exporté (profils par appareil, réglages remis après une veille, calculateur de piles, appui long, profils RGB par jeu, macros). L'export ne modifie rien sur cet ordinateur. S'il n'y a encore rien d'enregistré, il est refusé avec un message.
- **Transférer le fichier** : copiez-le sur une clé USB, un dossier partagé ou un espace cloud, puis sur l'autre ordinateur ouvrez Razer-Rust, page **Sauvegarde**, et cliquez sur **Importer une sauvegarde…**.
- **Importer une sauvegarde…** : le fichier choisi est d'abord **entièrement vérifié** (application, format, contenu de chaque catégorie, taille maximale de 4 Mo). S'il est abîmé, modifié ou étranger à Razer-Rust, il est refusé sans rien toucher. S'il est valide, un **aperçu** de son contenu s'affiche et rien n'est remplacé avant votre clic sur **Importer**.
- **Ce qui est remplacé** : chaque catégorie présente dans la sauvegarde **remplace entièrement** la même catégorie sur cet ordinateur (par exemple, les profils d'un appareil présents dans la sauvegarde remplacent tous ceux de cet appareil) ; ce qui n'est pas dans la sauvegarde n'est pas modifié. Les macros, les profils RGB par jeu, les piles et l'appui long sont rechargés immédiatement ; les profils sont disponibles tout de suite dans la page de chaque appareil.
- **Aucun réglage matériel n'est envoyé aux appareils au moment de l'import** : les réglages importés (réglages remis au démarrage et après une veille) s'appliqueront au prochain démarrage de l'application (ou réveil de l'ordinateur) ou quand vous appliquerez un profil. Le fichier de sauvegarde est du JSON lisible ; il ne contient que les réglages Razer-Rust, aucun mot de passe ni aucune donnée personnelle.

Le fichier a cette forme :

```json
{
  "application": "razer-rust",
  "type": "sauvegarde",
  "version": 1,
  "date": "2026-12-30 20:00 UTC",
  "fichiers": {
    "piles.json": { },
    "rgb_profiles.json": { },
    "mouse_hold.json": { },
    "macros.json": { },
    "settings.json": { },
    "profiles/00b9.json": { }
  }
}
```

### Remise automatique au démarrage et après une veille

Quand l'ordinateur s'endort, **ou quand il est complètement éteint puis rallumé**, la souris et le clavier peuvent perdre une partie de leurs réglages. En pratique, ils gardent eux-mêmes leur DPI, leurs étages, leur taux de sondage et leurs boutons ; **l'éclairage (RGB), lui, n'est pas conservé quand ils sont hors tension** et revient à celui d'usine. Razer-Rust remet alors les réglages enregistrés tout seul, sans aucune action :

- **au démarrage de l'application**, en particulier après un arrêt complet de Windows : les réglages enregistrés dans `settings.json` sont programmés tout de suite, et l'éclairage choisi dans Razer-Rust (vert fixe par défaut, autre effet ou couleur) revient sur le clavier et la souris dès qu'ils répondent ;
- après une veille : Razer-Rust **détecte la veille** parce que l'attente de sa boucle interne a duré bien plus longtemps que prévu (moins d'une seconde après le réveil) ;
- chaque appareil qui **répond de nouveau** (le clavier, puis la souris sans fil dès qu'elle se rallume, quelques secondes plus tard) est remis à jour : éclairage choisi, luminosité, DPI et étages, taux de sondage, boutons ;
- seuls les réglages qui ont **changé sur l'appareil** sont réécrits : si la souris a gardé sa sensibilité, rien n'est touché ; un étage DPI choisi avec le bouton physique de la souris est respecté ; l'éclairage, illisible sur ces appareils, est toujours renvoyé ;
- les essais sont silencieux (aucun message à l'écran) et espacés de 400 ms, pendant au plus 25 secondes après le démarrage, le réveil ou le retour de l'appareil ; un appareil encore endormi n'est jamais martelé ;
- le **mode réactif** du clavier ne s'interrompt plus au réveil : les touches restées enfoncées pendant la veille sont oubliées, une image complète est renvoyée, et une écriture qui échoue est retentée avec une poignée neuve pendant quelques secondes ;
- au tout premier contact avec un appareil qui n'a encore aucun réglage enregistré (installation neuve ou mise à jour), Razer-Rust **reprend son état actuel** (luminosité, DPI, étages, sondage, boutons) pour pouvoir le remettre tel quel dès la première veille. L'effet d'éclairage n'étant pas lisible sur ces appareils, il n'est enregistré qu'à partir du moment où vous en appliquez un depuis Razer-Rust : un réglage jamais choisi dans Razer-Rust n'est donc jamais imposé.

## Icône

L'icône de Razer-Rust (tuile sombre arrondie, touche en relief et éclair vert néon `#44D62C`) est **dessinée par calcul**, sans aucune dépendance :

```powershell
node tools/make-icon.mjs   # régénère assets/icon.png (256 px) et assets/icon.ico (16 à 256 px)
```

Elle est utilisée partout : icône de la **fenêtre** (`assets/icon.png`, via `with_icon`), icône de la **zone de notification** (reprise de la ressource de l'exécutable), icône de l'**exécutable** (incorporée à la compilation par `build.rs` : `windres` avec la toolchain GNU, `rc.exe` avec MSVC ; si l'outil manque, la compilation continue avec un avertissement et sans icône de ressource) et icône de l'**installateur** (`SetupIconFile`).

## Publier une nouvelle version (GitHub Actions)

Le workflow [`.github/workflows/release.yml`](.github/workflows/release.yml) construit, teste et publie tout seul une Release contenant l'archive portable et l'installateur :

1. Mettez à jour `version = "X.Y.Z"` dans `Cargo.toml`.
2. Validez et poussez, puis poussez un tag :

   ```powershell
   git add -A
   git commit -m "vX.Y.Z"
   git push
   git tag vX.Y.Z
   git push origin vX.Y.Z
   ```

3. L'onglet **Actions** du dépôt compile (release), lance les tests, crée `razer-rust-X.Y.Z-portable.zip` et `razer-rust-X.Y.Z-setup.exe` (Inno Setup) puis publie la Release `vX.Y.Z`. Le workflow vérifie que le tag correspond bien à la version de `Cargo.toml`.
4. Les applications déjà installées proposent la mise à jour au prochain démarrage.

Le workflow peut aussi être lancé à la main (onglet Actions → Release → Run workflow) en saisissant la version.

## Développement

```powershell
cargo build --release     # exécutable dans target\release\razer-rust.exe
cargo test --release      # tests (moteur réactif, heatmap progressive, Snap Tap multi-touches, lissage de la batterie, calculateur de piles et autonomie calculée, appui long souris, profils RGB par jeu (exécutable ou dossier), dispositions, macros, sauvegarde (export / import), versions, icône de notification)
```

- **Rust** édition 2024, [`eframe`/`egui` 0.38](https://github.com/emilk/egui) (rendu `glow`), `windows-sys` (HID, WinHTTP, crochets clavier et souris, boîte de dialogue « Parcourir… »), `serde`/`serde_json`. Pas de framework lourd, pas de WebView, pas de service en arrière-plan. Exécutable release d'environ 7,5 Mo.
- `src/razer.rs` : protocole HID Razer (feature reports 91 octets, CRC XOR, 3 tentatives).
- `src/devices.rs` : registre des appareils (Basilisk et Huntsman gérés en détail) et découverte automatique des autres produits Razer.
- `src/worker.rs` : thread unique qui pilote les appareils (dont le lissage de la batterie, l'alerte batterie faible et le compteur des piles), le réactif (prioritaire : la souris n'est plus interrogée pendant), le Snap Tap, les macros, les profils et les profils RGB par jeu (jeu au premier plan par exécutable ou par dossier, priorité sur le réactif, changement de profil), l'export et l'import des données ; l'interface ne fait qu'envoyer des commandes et recevoir des instantanés.
- `src/reactive.rs` : crochets bas niveau clavier (`WH_KEYBOARD_LL`) et souris (`WH_MOUSE_LL`) : moteur du réactif (matrice 5 × 15, codes scan physiques, heatmap progressive, couleur aléatoire ou fixe), Snap Tap logiciel (jusqu'à 8 touches, pile des touches tenues, réinjection des touches), lecture des raccourcis de macros, image personnalisée pour les profils RGB et appui long des boutons de la souris (machine à états testée : clic normal rejoué, raccourci déclenché une seule fois) ; le crochet souris n'est installé que si un raccourci d'appui long existe, et les boutons non liés le traversent sans être traités. Le rendu n'est envoyé que lorsque l'image change.
- `src/piles.rs` : calculateur de piles rechargeables (capacité, autonomie calculée d'après la capacité, temps d'utilisation cumulé, estimation du pourcentage restant).
- `src/mousehold.rs` : raccourcis sur appui long de la souris (seuil, actions multimédia ou macros, fichier `mouse_hold.json`).
- `src/backup.rs` : sauvegarde (export / import) de toutes les données dans un seul fichier JSON, validation de chaque catégorie, boîtes de dialogue Windows « Enregistrer sous » et « Ouvrir ».
- `src/rgbprofiles.rs` : profils RGB par jeu (couleurs par touche, exécutable ou dossier associé, fenêtre au premier plan, fenêtres ouvertes et boîte de dialogue « Parcourir… » sous Windows).
- `src/macros.rs` : stockage, enregistrement, lecture fidèle (codes scan, délais) et raccourcis F6–F12.
- `src/layout.rs` : disposition réelle du clavier Windows (langue + touches), pour afficher les bonnes lettres sur le schéma.
- `src/app.rs` : interface egui, écran de recherche de connexion, photos réelles, schémas vectoriels génériques, cartes de réglages, macros, page Sauvegarde.
- `src/update.rs` : vérification des Releases GitHub et téléchargement (WinHTTP).
- `src/tray.rs` : icône près de l'horloge (clic gauche = rouvrir, clic droit = Ouvrir / Quitter, bulle d'information, notifications Windows comme l'alerte batterie faible, recréation si l'explorateur redémarre) et instance unique (relance de l'exécutable = réafficher la fenêtre).
- `src/profiles.rs` : profils JSON dans `%APPDATA%\RazerRust\profiles`, reprise unique de l'ancien dossier.
- `src/hid.rs` : énumération HID et noms de produits.
- `build.rs`, `tools/make-icon.mjs`, `assets/icon.png`, `assets/icon.ico` : icône (génération, incorporation dans l'exécutable, fenêtre, installateur).
- `installer/razer-rust.iss`, `.github/workflows/release.yml` : installateur Inno Setup et publication automatique.

## Crédits et limites

- **Images produit © Razer**, utilisées uniquement pour illustrer vos appareils dans l'interface (Basilisk V3 X HyperSpeed, Huntsman Mini). Elles sont intégrées à l'exécutable. Les repères numérotés, les lettres de votre disposition et l'aperçu en direct sont ajoutés par Razer-Rust. Les visuels officiels du Huntsman Mini étant publiés en QWERTY, les lettres sont redessinées par-dessus la photo selon la disposition de votre PC.
- **Batterie de la souris** : le pourcentage est calculé par le firmware de la souris pour des piles alcalines ; avec des piles rechargeables il reste approximatif. Razer-Rust filtre les bonds isolés et propose un calculateur par temps d'utilisation (voir « Batterie et piles rechargeables »), mais ne peut pas lire la tension réelle.
- **Profils RGB par jeu** : les couleurs sont choisies à la main, touche par touche ; Razer-Rust ne lit pas les raccourcis configurés dans les jeux. Un profil s'applique quand l'exécutable associé est au premier plan (jeu en plein écran ou en fenêtre active), ou un programme lancé depuis le dossier du jeu (ou un sous-dossier). Le profil du jeu passe avant le réactif logiciel, qui reprend la main à la sortie du jeu. Pour rendre la main au réactif tout de suite, même en jeu : bouton **« Retirer »** sur la ligne du profil affiché, ou case **« Activer les profils de jeu »** décochée (interrupteur général des profils de jeu).
- **Snap Tap** : le firmware du Huntsman Mini ne le gère pas ; Razer-Rust l'émule par logiciel sur les touches choisies (deux par défaut : positions physiques A / D, jusqu'à huit) et doit donc rester ouvert.
- **Produits Razer non détaillés** : détection automatique, schéma générique et fonctions reconnues uniquement (pas de photo ni de plan des boutons).
- **Souris sans fil** : elle s'endort vite ; `--probe` peut alors répondre « délai dépassé » au premier essai.
- **Réactif et macros** : les touches simulées par un programme (macro, outil d'automatisation) ne sont ni enregistrées ni comptées par le réactif ; seules les vraies frappes comptent.
- Razer-Rust s'appelait **« Razer Lite »** jusqu'à la v0.2.0 : les profils et macros existants sont repris automatiquement, et le dépôt GitHub a été renommé (l'ancienne adresse redirige vers la nouvelle).
- Projet personnel, sans affiliation avec Razer Inc.