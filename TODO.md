# À faire

## Reporté
- Supabase (base et auth) et déploiement (Dockerfile, hébergement).

## Limites connues
- Dames, art. 6.3 FMJD : la réduction à 5 coups quand la dame seule occupe la grande
  diagonale n'est pas appliquée (la limite de 16 coups l'est).
- Classement : arrêter une manche exclut toute la paire, ce qui permet d'écarter une
  défaite annoncée.
- Le coût d'un appel interrompu (délai, arrêt) est inconnu et non compté ; le plafond de
  dépense peut être dépassé d'un appel.
- Un modèle à raisonnement long peut épuiser `max_tokens` (8000) : réponse vide, comptée
  comme essai raté.
- Limite de 4 parties simultanées non atomique.
- Un coup cliqué juste après un rafraîchissement part sans htmx (sans effet visible), et un
  coup refusé (double envoi, plateau périmé) peut afficher une page d'erreur en texte brut.
- Le classement ne filtre pas sur `prompt_version` : sans effet tant que seule `v1` existe,
  à traiter avant de changer le prompt.
- Pas de `favicon` (404 sans effet).
- Plateau toujours vu côté blancs.
- Replay : le chat n'est pas rafraîchi en direct sur une page `?ply=`.

## Avant toute exposition réseau
- HTTPS et cookie `Secure`.
- Sessions révocables (un cookie volé reste valable 7 jours, même après déconnexion).
- Limitation de débit derrière un proxy (IP réelle) et purge de ses compteurs.
- Confirmation d'e-mail, réinitialisation de mot de passe, temps de réponse du login
  identique pour un compte inconnu.
- Rôle PostgreSQL distinct du propriétaire, avec des policies RLS.
