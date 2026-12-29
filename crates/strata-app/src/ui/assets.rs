//! Strata's own assets, on top of gpui-kit's.

use std::borrow::Cow;

use gpui_kit::{AssetSource, Result, SharedString};

/// The agents' logos, by asset path.
const OWN: [(&str, &[u8]); 2] = [
    ("agents/claude.svg", include_bytes!("../../assets/agents/claude.svg")),
    ("agents/cursor.svg", include_bytes!("../../assets/agents/cursor.svg")),
];

/// gpui-kit's assets, plus [`OWN`].
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match OWN.iter().find(|(own, _)| *own == path) {
            Some((_, bytes)) => Ok(Some(Cow::Borrowed(bytes))),
            None => gpui_kit::assets::AllAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::AllAssets.list(path)?;
        paths.extend(OWN.iter().filter(|(own, _)| own.starts_with(path)).map(|(own, _)| SharedString::from(*own)));
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use super::{AssetSource, Assets};
    use crate::ui::theme::agent_logo;
    use strata_core::agent::AgentKind;

    #[test]
    fn every_agent_logo_is_an_asset() {
        for agent in [AgentKind::ClaudeCode, AgentKind::Codex, AgentKind::Cursor] {
            if let Some((path, _)) = agent_logo(&agent) {
                let svg = Assets.load(path).unwrap().expect(path);
                assert!(svg.starts_with(b"<svg"), "{path}");
            }
        }
        assert!(Assets.load("icons/check.svg").unwrap().is_some(), "gpui-kit's icons still load");
    }
}
