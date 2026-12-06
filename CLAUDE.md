# Versus Game LLM

App locale en Rust : des LLM s'affrontent aux échecs et aux dames 10x10.

- `crates/core` (paquet `game-core`) : trait `Game`, moteurs. Nouveau jeu = implémenter
  `Game` + variante de `GameKind` (et la contrainte `check (kind in …)` en base).
- `crates/llm` : client OpenRouter, protocole (`PROMPT_VERSION` à incrémenter si le prompt
  change), orchestrateur, CLI `versus`.
- `crates/web` : Axum, Askama, HTMX + SSE, sqlx (requêtes à l'exécution), migrations.

Périmètre actuel : 100 % local, pas de Supabase ni de déploiement.

Styles : Tailwind v4, source `crates/web/styles/app.css`. Ne pas éditer `static/style.css` :
le reconstruire avec `npm run css` et le versionner. Pas de classes assemblées à
l'exécution (utiliser des attributs `data-*`), pas de style en ligne (CSP).

Avant tout commit : `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test`
(plus `-- --include-ignored` avec `DATABASE_URL` pour le parcours web).

- Pas de `unwrap`/`expect` hors tests (lints du workspace).
- Aucun test ne doit appeler une API payante.
- La clé OpenRouter ne sort jamais du serveur et n'est jamais journalisée.
- Tout texte venant d'un LLM est non fiable : échappé dans le HTML (jamais `|safe`).
- Réponses et interface en français. Rien hors périmètre ; bugs mineurs dans `TODO.md`.

## Skills
- Code Rust : rust-best-practices
- Fin de chaque étape : security-review sur le diff
- Interface : impeccable pour la direction et l'audit, emil-design-eng pour les finitions