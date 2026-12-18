# Lanceur

Un launcher de jeux pour Windows, écrit en Rust (egui).

- Trouve tout seul les jeux **Steam, Epic, GOG, Battle.net, Riot** (VALORANT…) et **War Thunder**. Les autres s'ajoutent en glissant leur raccourci ou leur `.exe` sur la fenêtre.
- Récupère les bannières sur Steam ou l'Epic Games Store. On peut aussi glisser sa propre image.
- Affiche les mises à jour et les erreurs des jeux Steam, avec un bouton « Tout mettre à jour ».
- 6 thèmes, et des fonds animés Wallpaper Engine, téléchargés pour tourner même sans Wallpaper Engine.
- Écran de démarrage et mise à jour automatique depuis les versions GitHub.

## Installer

Télécharge `LanceurSetup-vX.Y.Z.exe` depuis les [versions](https://github.com/gfloxe/lanceur/releases/latest) et lance-le. Pas besoin d'être administrateur.

## Compiler

```powershell
cargo run --release
```

## Publier une version

1. Change `version` dans `Cargo.toml`, puis commit.
2. `git tag vX.Y.Z` puis `git push origin vX.Y.Z`.

GitHub Actions compile le launcher, fabrique l'installateur et le publie. Les launchers déjà installés se mettent à jour à leur prochain démarrage.
