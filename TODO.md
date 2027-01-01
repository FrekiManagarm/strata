# TODO

Ce qui reste à faire côté fonctionnel, par ordre de priorité. Mis à jour le 2027-01-01.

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
- [x] Sauvegarder l'historique des requêtes (`console_history.json`, 500 dernières).
- [x] Sélecteur explicite de connexion, avec la couleur de l'environnement. Sans choix, la console suit la
      dernière table ouverte.
- [ ] Plan de requête : `EXPLAIN` estimé d'abord, puis un bouton « Measure » qui lance `EXPLAIN ANALYZE` en lecture
      seule, jamais automatiquement (sur une vraie base, le plan est toujours vide aujourd'hui).

## 4. Vue Data : suites de la stabilisation

- [ ] Éditer les tables à clé primaire composite : clé multi-colonnes dans la grille, le changeset et le SQL
      d'Apply (aujourd'hui en lecture seule).
- [ ] Filtres suggérés pour Postgres (`suggested_filters` renvoie `vec![]` ; seul le mock en propose).
- [ ] Ne pas rapatrier en entier les grosses valeurs (`bytea`, longs textes, JSON) : tronquer côté serveur et
      charger la valeur complète à la demande dans l'inspecteur.
- [ ] Rouvrir au démarrage la dernière table consultée (via `Backend::start_view`).
- [x] Insertion et duplication de lignes depuis la grille, en brouillon comme le reste.
- [x] `INSERT` depuis la console et les agents, sur les mêmes brouillons.
- [ ] Insertion dans les tables sans clé primaire ou à clé composite (en lecture seule aujourd'hui).

## 5. Grandes fonctionnalités : la confiance entre l'agent, l'utilisateur et la base

Dans cet ordre. Le relais MCP (§1), dont dépend tout ce qui touche aux agents, est en place sur macOS et Linux.

### 5.1 Aperçu de l'impact avant Apply (dry-run)

- [ ] Exécuter le change set dans une transaction suivie d'un `ROLLBACK` et montrer le nombre réel de lignes
      touchées, les suppressions en cascade (`ON DELETE CASCADE`), les triggers déclenchés et les contraintes
      qui échoueraient (FK, unique, check).
- [ ] L'afficher dans la boîte de dialogue d'Apply et dans la review des sessions d'agents.

### 5.2 Journal des Apply et Undo

- [ ] Enregistrer chaque Apply : l'état des lignes avant modification, l'auteur (l'utilisateur ou tel agent,
      avec son message), la connexion et la date.
- [ ] Écran d'historique des Apply par connexion (sert aussi d'audit).
- [ ] Annuler un Apply : générer le change set inverse, qui repasse en draft avant d'être appliqué.

### 5.3 Changements de schéma en drafts (DDL)

- [ ] Intercepter les `ALTER TABLE`, `CREATE INDEX`, `DROP …` (console et agents) comme drafts, au même titre
      que les `INSERT`, `UPDATE` et `DELETE`.
- [ ] Review avec un diff de schéma et une analyse de risque : verrou `ACCESS EXCLUSIVE`, réécriture de table,
      `CREATE INDEX` sans `CONCURRENTLY`, `NOT NULL` sans valeur par défaut sur une grosse table.
- [ ] Exporter le draft en fichier de migration (sqlx, Prisma, Drizzle, Rails…) au lieu de l'appliquer.

### 5.4 Politique de données pour les agents

- [ ] Marquer des colonnes comme sensibles par connexion (emails, tokens, données personnelles) : ce qu'un agent
      lit via MCP est masqué ou haché.
- [ ] Limites de lecture pour les agents : nombre de lignes maximal, `EXPLAIN` automatique qui refuse les
      requêtes trop coûteuses.

## 6. Autres pistes

- [ ] Moniteur d'activité : requêtes en cours, verrous, `pg_stat_statements`, propositions d'index.
      Annuler une requête (`pg_cancel_backend`) passe aussi par un draft.
- [ ] Diff de schéma entre environnements (staging vs prod), avec le DDL de rattrapage en draft (voir 5.3).
- [ ] Import CSV/JSON en drafts d'`INSERT`, avec le diff habituel (rejoint l'insertion depuis la grille, §4).
- [ ] Diagramme de schéma (ER), navigable depuis l'explorateur.
- [ ] Notifications macOS et badge dans le Dock quand une session d'agent attend une review.

## Plus tard

- [ ] Builds Windows dans les releases (voir aussi `strata mcp` sur Windows, §1).
- [ ] MySQL et SQLite (marqués « soon » dans le formulaire, pas prévus pour l'instant).
