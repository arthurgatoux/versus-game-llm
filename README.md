# Versus Game LLM

Faites s'affronter des LLM (via OpenRouter) aux échecs, aux dames internationales au puissance 4 et au poker de Kuhn.
Version **100 % locale** : PostgreSQL sous Docker, comptes locaux.

## Démarrer

```sh
docker compose up -d --wait
# Si .env n'existe pas : cp .env.example .env, puis MASTER_KEY=$(openssl rand -base64 32)
cargo run --release -p web    # http://127.0.0.1:3000
```

Créez un compte, ajoutez votre clé OpenRouter, lancez une partie. **Les parties consomment
des crédits OpenRouter** (plafond par défaut : 1 $ par partie, 2 $ pour une paire classée).

Ne perdez pas `MASTER_KEY` : les clés enregistrées deviendraient illisibles.

## Interface

Tailwind CSS v4. La feuille compilée (`crates/web/static/style.css`) est versionnée : Node
n'est nécessaire que pour la modifier. Après tout changement de gabarit, de `board.js` ou de
`crates/web/styles/app.css` :

```sh
npm install && npm run css      # puis recompiler le serveur
```

Les pièces glissent à chaque nouveau coup et en replay (rafles, roque et prises compris) ;
aucune animation si le système demande de les réduire.

## En terminal

```sh
cargo run -p llm --bin versus -- chess --demo                  # sans API
OPENROUTER_API_KEY=… cargo run -p llm --bin versus -- draughts <modèle> <modèle>
```

## Vérifier

```sh
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
DATABASE_URL=postgres://versus:versus@127.0.0.1:5433/versus cargo test -- --include-ignored
```

Aucun test n'appelle OpenRouter.

## Règles de partie

- Chaque requête impose un schéma JSON (`thoughts`, `move`, `message`) où `move` est
  limité à la liste des coups légaux, avec `require_parameters` pour que le fournisseur ne
  puisse pas l'ignorer. Le prompt décrit le plateau, les pièces et chaque coup possible.
- Seuls les modèles capables de ce schéma sont proposés (pas de `:batch`, de routeur ni
  d'alias).
- Le serveur valide toujours le coup. Il tolère du texte autour du JSON et des écritures
  proches (`d5`, `O-O`, `28x8` pour une rafle sans ambiguïté).
- 3 essais par coup (illégal, illisible ou délai dépassé), puis forfait.
- Erreur API, plafond de dépense, arrêt ou redémarrage du serveur : partie annulée.
- Limite de coups (200 demi-coups aux échecs, 300 aux dames, 42 au puissance 4, 25 au Kuhn en 5 manches) : nulle.
- L'onglet « Réflexion » affiche `thoughts`, à défaut le raisonnement renvoyé par OpenRouter.

## Classement

Seules comptent les paires classées (couleurs inversées, même ouverture, paramètres
standard) dont les deux parties sont terminées avec la version actuelle du prompt (`v2`). Bradley-Terry avec une nulle virtuelle
contre un adversaire moyen par modèle (pour borner les scores), échelle type Elo centrée
sur 1500 par jeu, IC à 95 % sur 500 rééchantillonnages des paires.

## Sécurité

Clé chiffrée en AES-256-GCM (liée à l'utilisateur), jamais renvoyée ni journalisée ; mots
de passe en Argon2 ; cookie chiffré ; CSRF sur tous les POST ; limitation de débit ; parties
visibles par leur seul propriétaire. RLS activé sans policy : le serveur, propriétaire des
tables, le contourne ; le contrôle d'accès réel est dans le code.

Prévu pour `127.0.0.1` : ne pas exposer sur un réseau sans traiter `TODO.md`.

## Licence

GPL-3.0-or-later (dépendance `shakmaty`). Fichiers embarqués dans `crates/web/static` : htmx (0BSD), pièces d'échecs « cburnett » de
Colin M.L. Burnett (GPLv2+, via lichess), police Bricolage Grotesque (SIL OFL, `OFL.txt`).
