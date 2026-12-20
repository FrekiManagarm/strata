//! ⌃Tab recent contexts, like Alt-Tab: the last places the navigator was,
//! newest first. Holding ⌃, each Tab steps to the next (⇧ backwards) and
//! letting go of ⌃ switches to the highlighted one; ↵ or a click too, Esc
//! closes. The workspace keeps the list and routes the keys; this view
//! draws the cards.

use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app::navigator::Place;
use crate::ui::*;
use strata_core::connection::Environment;

pub enum RecentEvent {
    Pick(Place),
    Dismiss,
}

/// A recent place with what its card shows.
pub struct RecentCard {
    pub place: Place,
    pub connection: String,
    pub environment: Environment,
    /// `database / schema`.
    pub path: String,
}

pub struct RecentContexts {
    cards: Vec<RecentCard>,
    selected: usize,
    /// Opened with ⌃Tab: letting go of ⌃ picks the highlighted card.
    held: bool,
}

impl EventEmitter<RecentEvent> for RecentContexts {}

impl RecentContexts {
    /// `selected` starts on the previous place, the one ⌃Tab goes back to.
    pub fn new(cards: Vec<RecentCard>, held: bool) -> Self {
        let selected = usize::from(cards.len() > 1);
        Self { cards, selected, held }
    }

    pub fn step(&mut self, back: bool, cx: &mut Context<Self>) {
        let n = self.cards.len().max(1);
        self.selected = if back { (self.selected + n - 1) % n } else { (self.selected + 1) % n };
        cx.notify();
    }

    pub fn held(&self) -> bool {
        self.held
    }

    pub fn pick(&self, cx: &mut Context<Self>) {
        match self.cards.get(self.selected) {
            Some(card) => cx.emit(RecentEvent::Pick(card.place.clone())),
            None => cx.emit(RecentEvent::Dismiss),
        }
    }
}

impl Render for RecentContexts {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cards = self.cards.iter().enumerate().map(|(i, card)| {
            let on = i == self.selected;
            let place = card.place.clone();
            div()
                .id(SharedString::from(format!("recent-{i}")))
                .w(px(180.))
                .h(px(128.))
                .flex()
                .flex_col()
                .justify_between()
                .p(px(14.))
                .rounded(px(16.))
                .border_2()
                .border_color(if on { c(ACCENT) } else { ca(0) })
                .bg(if on { c(PANEL) } else { ca(0xFFFFFF8C) })
                .cursor_pointer()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(led(env_color(card.environment), 7.))
                        .child(lab(card.environment.label())),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .min_w_0()
                        .child(div().truncate().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).text_color(c(STRONG)).child(card.connection.clone()))
                        .child(div().truncate().font_family(mono()).text_size(px(11.)).text_color(c(MUTED)).child(card.path.clone())),
                )
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(RecentEvent::Pick(place.clone()))))
        });

        backdrop("recent-backdrop", 0x2E)
            .flex()
            .justify_center()
            .items_center()
            .on_click(cx.listener(|_, _, _, cx| cx.emit(RecentEvent::Dismiss)))
            .child(
                div()
                    .id("recent")
                    .flex()
                    .gap(px(8.))
                    .p(px(12.))
                    .rounded(px(24.))
                    .bg(ca(0xDCDCD7DB))
                    .border_1()
                    .border_color(ca(0x0000000F))
                    .shadow_2xl()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .children(cards),
            )
    }
}
