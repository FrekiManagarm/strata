# TODO

Ce qui reste à faire côté fonctionnel, par ordre de priorité. Mis à jour le 2026-12-12.

## 1. Agents : le relais MCP (« build step 6 »)

- [ ] `strata mcp` : relais stdio ↔ socket locale (socket Unix sur macOS/Linux, pipe nommé sur Windows).
      Répondre « Open Strata » quand l'app ne tourne pas (`crates/strata-mcp`).
- [ ] Côté app : serveur sur la socket locale et outils MCP exposés aux agents.
- [ ] Vraies sessions d'agents : les écritures arrivent comme drafts dans la file de review, puis sont appliquées
      ou rejetées sur la vraie base (`agent_sessions` / `resolve_session` passent encore par le mock).
- [ ] Sauvegarder les accès des agents par connexion (aujourd'hui en mémoire, perdus au redémarrage).

## 2. Explorateur de vecteurs

- [ ] Remplacer le mock de `nearest_neighbors` par une vraie requête pgvector : détection des colonnes `vector`,
      choix de l'opérateur de distance (`<->`, `<=>`, `<#>`).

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

## 5. Grandes fonctionnalités : la confiance entre l'agent, l'utilisateur et la base

Dans cet ordre, après le relais MCP (§1), dont dépend tout ce qui touche aux agents.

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
      que `UPDATE` et `DELETE`.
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

- [ ] MySQL et SQLite (marqués « soon » dans le formulaire, pas prévus pour l'instant).
