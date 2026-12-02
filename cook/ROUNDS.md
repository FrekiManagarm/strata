# Cook ledger: compact connection dialog

Started: 2026-12-01 10:37 CET
Time: floor none | cap 1.5h (ends 12:07)
Bar (UI, /100): structure 90 | compactness 90 | polish 90 | legibility 90 | safety cues 100
Measured bar: whole dialog incl. footer fits in 1440x900, SSH collapsed.
Calibration offset: none yet
Gate: stills approved [no] | final: the dialog in the app (no render step)
Best so far: round 1, `cook/stills/r01/`

## Decisions
- 10:40 Defaults accepted by the user ("non rien d'autre à ajouter").
- 10:55 Harness first used keystrokes + full-display capture; it captured the user's browser while they worked. Capture deleted, user told. Replaced by a debug-only `STRATA_DEV_OPEN` hook (opens the dialog at startup, no focus steal) and window-only capture by CGWindowID.
- 10:58 Engine picker shrunk to a fixed chip: only PostgreSQL is available, so a picker would offer nothing.
- 10:58 `cook/` added to .gitignore (local run state).

## User feedback inbox
- 10:37 "Il faudrait que ça soit un peu plus compact" | round 1 | open

---

## Round 01

Time: 10:45 to 11:05
Focus: whole dialog structure, because it overflowed the window (baseline r00: cut at "Color").
Changes:
- Rows: label column + borderless inline inputs, 38px rows, grouped in 3 cards (Connection, Environment, Behaviour).
- Environment cards -> segmented control with description in the row; read-only switch -> Access segmented; engine chips -> header chip.
Stills: `cook/stills/r01/` | Side by side: `cook/compare/r01/`

Measured:
- S01 fits in 1440x900 with footer visible: yes (r00: no).
- S02 (password command + SSH open) overflows and scrolls: expected per brief.

Scores, eyeballed: critic median (2 critics, same model)
| Shot | Structure | Compact | Polish | Legibility |
|---|---|---|---|---|
| S01 | 87 | 88.5 | 77.5 | 83.5 |
Own score (logged, never decides): 85 / 90 / 82 / 85

Top gaps from critics:
1. Dividers full-bleed and a divider under the last row; inset them, none after last.
2. Right-side controls inconsistent: Project wide box, timeout monospace, mixed heights.
3. Environment selected = orange text vs Access selected = white pill; unify, show env color as a dot.
4. Engine chip noisy ("MySQL, SQLite soon"); label column too wide; Fill in button oversized.
5. Hierarchy: section "ENVIRONMENT" + row "Environment" redundant; keychain note crowds footer; port ": 5432" gap.

Stop check: bar [no] | stills approved [no] -> next round
Next focus: polish (gaps 1-5).

Note: round times above were estimates; the clock read 10:51 after round 5. Real elapsed for rounds 1-8: about 20 min.

## Rounds 02-08 (summary)

| Round | Focus | Structure | Compact | Polish | Legibility |
|---|---|---|---|---|---|
| 02 | inset dividers, one control height, env dots, header/footer cleanup | 87.5 | 89.5 | 82 | 87 |
| 03 | Project right-aligned, port ":", saturated dots, ghost Cancel, header tile | 91.5 | 91 | 83.5 | 87 |
| 04 | same-width boxes, engine tag, small switch, accent Fill in, env copy | 91.5 | 90 | 83.5 | 85.5 |
| 05 | label/title weights, filled boxes, Test width, empty-ring swatch | 92 | 90.5 | 84.5 | 87 |
| 06 | inputs flush with row edges, ban swatch, Fill in only with a URL, engine as text | 92.5 | 91 | 86.5 | 88 |
| 07 | engine as subtitle, selected segment hairline, box outline, SSH copy, port width | 92 | 90 | 84 | 87 |
| 08 | header spacing, "Changes go through a draft." | not scored | | | |

All scores eyeballed: median of 2 fresh-context critics (same model). Calibration offset: none (no user estimate yet).
Measured every round: S01 fits in 1440x900 with the footer visible (r01-r08 yes; r00 no).

Decisions:
- No ⌘↵ hint on Save: the shortcut doesn't exist under overlays; a hint would lie.
- Access keeps its one-line explanation (safety setting), accepted taller row.
- SSH switch styling is gpui-kit's; left as is.
- Polish plateaus at 84-87 by critic median; stopping to ask the user (Gate) rather than chase critic noise.

Stop check: structure + compactness meet bar; polish/legibility below 90 by critics | stills approved [pending] -> Gate
