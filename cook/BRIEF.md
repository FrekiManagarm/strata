# Brief: compact connection dialog

Target: make Strata's "New connection" dialog more compact, structured like R01. Stack: Rust + GPUI (gpui-kit), `crates/strata-app/src/views/connection.rs`.
References: cook/refs/R01 (originally `images/2.png`, a DBdelve screenshot), recreate its structure closely (grouped cards, label left and field inline, no per-field box), in Strata's own tokens (colors, fonts, radii from CLAUDE.md).
Bar (UI, eyeballed /100): structure vs R01 [90], compactness [90], Strata design fidelity [90], legibility and hierarchy [90], safety cues (env color + label, prod lock) [100].
Measured bar: the whole dialog incl. footer fits without scrolling in the default 1440x900 window, SSH collapsed.
Calibration offset: none yet.
Rules: no new features, no removed features (keep URL paste, engine, env, SSH, password command + expiry, access, color, project, timeout, test, save). Environment becomes a 3-choice segmented control, each with its color, description of the active one below. Slop ban list from the skill.
Time: hard cap 1.5h. Started: 2026-12-01 10:37 CET.
Deliverable: the dialog in the app, approved stills. No video.
Permissions: download no, push no, publish no.
User's words: "Il faudrait que ça soit un peu plus compact", "je voudrais qu'on ajoute les options comme expires after et la partie behaviour comme sur l'image qui vient de dbdelve".
