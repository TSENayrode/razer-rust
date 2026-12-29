# Razer Lite

**Contrôle léger de vos périphériques Razer, sans Synapse.** Interface sombre néon verte, en français, pensée pour être simple : tout ce qui compte tient dans une seule fenêtre.

![Aperçu — souris](artifacts/ui-mouse.png)

## Ce que fait Razer Lite

| Appareil | Réglages |
|---|---|
| **Razer Basilisk V3 X HyperSpeed** (souris sans fil, PID `00B9`) | Batterie et état de charge, sensibilité DPI et étages, taux de sondage, éclairage RGB (Fixe, Respiration, Spectre, Vague, Réactif, Éteint), boutons (couche normale et HyperShift), gâchette multifonction du pouce, luminosité |
| **Razer Huntsman Mini** (clavier 60 %, PID `0257`) | Éclairage RGB (6 effets), couleur, vitesse, luminosité, **Réactif logiciel** avec aperçu en direct |
| **Casque & micro** | Volume et sourdine des périphériques audio par défaut de Windows |
| **Profils** | Enregistrement des réglages complets de chaque appareil, application en un clic, ré-application automatique du dernier profil au démarrage |

### Vos appareils en photo

- La carte **VOTRE SOURIS** affiche la **photo réelle** de la Basilisk V3 X HyperSpeed, détourée, avec 8 repères numérotés interactifs : survolez un repère (ou un réglage plus bas) pour voir la zone correspondante s'allumer.
- La carte **VOTRE CLAVIER** affiche la **photo réelle** du Huntsman Mini, avec les **lettres AZERTY superposées** aux touches et, quand le réactif logiciel est actif, l'**aperçu en direct** de l'éclairage envoyé au clavier (chaque touche prend sa couleur, les voisines reçoivent le halo).
- Les photos sont **intégrées à l'exécutable** : aucune image externe, aucun téléchargement, aucun dossier `assets` à transporter.
- Pour un autre produit Razer (PID inconnu), l'application reprend automatiquement ses **schémas vectoriels** (dégradés, reflets, ombres).

![Aperçu — clavier](artifacts/ui-keyboard.png)
![Aperçu — réactif en direct](artifacts/reactive.png)

### Réactif logiciel (clavier)

Chaque appui allume la touche pressée d'une couleur vive (une teinte différente à chaque nouvel appui) ; marteler une touche fait monter la luminosité jusqu'à 100 % et diffuse un halo sur les touches voisines, puis tout s'éteint en douceur. La frappe n'est jamais bloquée ni modifiée (le clavier est simplement éclairé par l'application). Réglages : **Vitesse** (Douce → Vive) et **Halo sur les voisines** (0 → 100 %).

> Snap Tap et les macros sont indiqués **« Bientôt »** dans l'application : le Huntsman Mini ne gère pas le Snap Tap dans son firmware, il faudra une émulation logicielle.

## Installation

### Installateur (recommandé)

Téléchargez `razer-lite-<version>-setup.exe` dans la dernière [Release](../../releases/latest), lancez-le et suivez l'assistant. Il installe Razer Lite dans `Program Files`, crée un raccourci dans le menu Démarrer (et sur le Bureau si vous cochez l'option) et ajoute un désinstalleur.

### Version portable

Téléchargez `razer-lite-<version>-portable.zip`, décompressez-le où vous voulez et lancez `razer-lite.exe`. Aucune installation, aucune dépendance.

## Mise à jour depuis l'application

Au démarrage, Razer Lite interroge en arrière-plan la dernière Release publiée sur ce dépôt (sans jamais bloquer l'interface). Si une version plus récente existe, un bouton **« Mise à jour vX.Y.Z disponible · Installer maintenant »** apparaît en bas de la barre latérale : un clic télécharge l'installateur et le lance (l'installateur ferme l'application en cours, remplace l'exécutable et redémarre la nouvelle version).

En ligne de commande :

```powershell
razer-lite.exe --check-update            # affiche la dernière version publiée et si une mise à jour est disponible
razer-lite.exe --check-update --download # télécharge en plus le fichier dans %LOCALAPPDATA%\RazerLite\updates
```

## Commandes

| Commande | Rôle |
|---|---|
| `razer-lite.exe` | Interface graphique |
| `razer-lite.exe --probe` | Diagnostic en lecture seule dans la console : interfaces HID, mode, batterie, DPI, étages, taux de sondage, boutons, luminosité, audio Windows |
| `razer-lite.exe --selftest` | Test de bout en bout du moteur (lectures puis écritures neutres) |
| `razer-lite.exe --check-update` | Vérifie la dernière Release GitHub (ajoutez `--download` pour récupérer le fichier) |

Variable d'environnement : `RAZER_LITE_SELECT=00b9` (ou `0257`, ou `casque`) choisit l'appareil affiché au démarrage ; `RAZER_LITE_SCHEMA=1` force les schémas vectoriels à la place des photos.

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

3. L'onglet **Actions** du dépôt compile (release), lance les tests, crée `razer-lite-X.Y.Z-portable.zip` et `razer-lite-X.Y.Z-setup.exe` (Inno Setup) puis publie la Release `vX.Y.Z`. Le workflow vérifie que le tag correspond bien à la version de `Cargo.toml`.
4. Les applications déjà installées proposent la mise à jour au prochain démarrage.

Le workflow peut aussi être lancé à la main (onglet Actions → Release → Run workflow) en saisissant la version.

## Développement

```powershell
cargo build --release     # exécutable dans target\release\razer-lite.exe
cargo test --release      # tests (moteur réactif AZERTY, halos, comparaison de versions)
```

- **Rust** édition 2024, [`eframe`/`egui` 0.38](https://github.com/emilk/egui) (rendu `glow`), `windows-sys` (HID, audio Core Audio, WinHTTP), `serde`/`serde_json`. Pas de framework lourd, pas de WebView, pas de service en arrière-plan.
- `src/razer.rs` : protocole HID Razer (feature reports 91 octets, CRC XOR, 3 tentatives).
- `src/worker.rs` : thread unique qui pilote les appareils, l'audio, le réactif et les profils ; l'interface ne fait qu'envoyer des commandes et recevoir des instantanés.
- `src/reactive.rs` : moteur du réactif logiciel (crochet clavier `WH_KEYBOARD_LL` observateur, matrice 5 × 15, scancodes physiques AZERTY, halo, décroissance).
- `src/app.rs` : interface egui, photos réelles et schémas vectoriels de secours.
- `src/update.rs` : vérification des Releases GitHub et téléchargement (WinHTTP).
- `src/profiles.rs` : profils JSON dans `%APPDATA%\RazerLite\profiles`.
- `assets/` : photos sources (`.png`/`.jpg`) et leurs pixels bruts (`.rgba`) incorporés à l'exécutable.

## Crédits et limites

- **Images produit © Razer**, utilisées uniquement pour illustrer vos appareils dans l'interface (Basilisk V3 X HyperSpeed, Huntsman Mini). Les repères numérotés, les lettres AZERTY superposées et l'aperçu en direct sont ajoutés par Razer Lite. Les visuels officiels du Huntsman Mini étant publiés en QWERTY, les lettres AZERTY sont redessinées par-dessus la photo.
- Le « Casque & micro » pilote le volume et la sourdine des périphériques audio par défaut de Windows ; les basses et l'égaliseur ne sont pas pilotables via Core Audio (utilisez Realtek Audio Console ou `mmsys.cpl`).
- Projet personnel, sans affiliation avec Razer Inc.