# TODO

Ce qui reste à faire côté fonctionnel, par ordre de priorité. Mis à jour le 2026-12-09.

## 1. Agents : le relais MCP (« build step 6 »)

- [x] `strata mcp` : relais stdio ↔ socket Unix locale (macOS/Linux). Répond « Strata isn't running » quand
      l'app ne tourne pas, et rejoue la poignée de main de l'agent quand elle revient (`crates/strata-mcp`).
- [ ] `strata mcp` sur Windows : pipe nommé, côté app et côté relais.
- [x] Côté app : serveur sur la socket locale et outils MCP exposés aux agents.
- [x] Vraies sessions d'agents : les écritures arrivent comme drafts dans la file de review, puis sont appliquées
      ou rejetées sur la vraie base (`propose_changes`, sessions gardées dans `agent_sessions.json`).
- [x] Sauvegarder les accès des agents par connexion (`agent_access` dans `connections.toml`).

## 2. Explorateur de vecteurs

- [ ] Remplacer le mock de `nearest_neighbors` par une vraie requête pgvector : détection des colonnes `vector`,
      choix de l'opérateur de distance (`<->`, `<=>`, `<#>`). D'ici là, l'écran est masqué sur une vraie base
      (`Backend::explores_vectors`).

## 3. Console SQL

- [ ] Requêtes sauvegardées (`saved_queries` renvoie `vec![]`).
- [ ] Sauvegarder l'historique des requêtes (aujourd'hui en mémoire).
- [ ] Sélecteur explicite de connexion (aujourd'hui : la connexion de la dernière table ouverte).

## 4. Vue Data : suites de la stabilisation

- [ ] Éditer les tables à clé primaire composite : clé multi-colonnes dans la grille, le changeset et le SQL
      d'Apply (aujourd'hui en lecture seule).
- [ ] Filtres suggérés pour Postgres (`suggested_filters` renvoie `vec![]` ; seul le mock en propose).
- [ ] Ne pas rapatrier en entier les grosses valeurs (`bytea`, longs textes, JSON) : tronquer côté serveur et
      charger la valeur complète à la demande dans l'inspecteur.
- [ ] Rouvrir au démarrage la dernière table consultée (via `Backend::start_view`).
- [ ] Insertion de lignes depuis la grille (seuls la modification et la suppression existent).

## Plus tard

- [ ] MySQL et SQLite (marqués « soon » dans le formulaire, pas prévus pour l'instant).
