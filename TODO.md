# TODO

Ce qui reste à faire côté fonctionnel, par ordre de priorité. Mis à jour le 2026-12-04.

## En cours

- [ ] **Réglages de connexion** (branche `feat/connection-settings`) : dialogue compact, tous les réglages
      enregistrés, édition d'une connexion existante.

## 1. Connexions : suites

- [ ] Tunnel SSH réel dans `strata-db` (option retirée du formulaire en attendant).
- [ ] Couleur par connexion (champ `color`, pastille dans l'explorateur), prévue dans le design r08.
- [ ] Renommer une connexion (déplacer l'entrée du trousseau avec elle).
- [ ] Supprimer une connexion depuis l'app.

## 2. Agents : le relais MCP (« build step 6 »)

- [ ] `strata mcp` : relais stdio ↔ socket locale (socket Unix sur macOS/Linux, pipe nommé sur Windows).
      Répondre « Open Strata » quand l'app ne tourne pas (`crates/strata-mcp`).
- [ ] Côté app : serveur sur la socket locale et outils MCP exposés aux agents.
- [ ] Vraies sessions d'agents : les écritures arrivent comme drafts dans la file de review, puis sont appliquées
      ou rejetées sur la vraie base (`agent_sessions` / `resolve_session` passent encore par le mock).
- [ ] Sauvegarder les accès des agents par connexion (aujourd'hui en mémoire, perdus au redémarrage).

## 3. Explorateur de vecteurs

- [ ] Remplacer le mock de `nearest_neighbors` par une vraie requête pgvector : détection des colonnes `vector`,
      choix de l'opérateur de distance (`<->`, `<=>`, `<#>`).

## 4. Console SQL

- [ ] Requêtes sauvegardées (`saved_queries` renvoie `vec![]`).
- [ ] Sauvegarder l'historique des requêtes (aujourd'hui en mémoire).
- [ ] Sélecteur explicite de connexion (aujourd'hui : la connexion de la dernière table ouverte).

## 5. Vue Data : suites de la stabilisation

- [ ] Éditer les tables à clé primaire composite : clé multi-colonnes dans la grille, le changeset et le SQL
      d'Apply (aujourd'hui en lecture seule).
- [ ] Filtres suggérés pour Postgres (`suggested_filters` renvoie `vec![]` ; seul le mock en propose).
- [ ] Ne pas rapatrier en entier les grosses valeurs (`bytea`, longs textes, JSON) : tronquer côté serveur et
      charger la valeur complète à la demande dans l'inspecteur.
- [ ] Rouvrir au démarrage la dernière table consultée (via `Backend::start_view`).
- [ ] Insertion de lignes depuis la grille (seuls la modification et la suppression existent).

## Plus tard

- [ ] MySQL et SQLite (marqués « soon » dans le formulaire, pas prévus pour l'instant).
