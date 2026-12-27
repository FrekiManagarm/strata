//! ⌃Tab recent places, like Alt-Tab: the last places the navigator was,
//! newest first. Holding ⌃, each Tab steps to the next (⇧ backwards) and
//! letting go of ⌃ switches to the highlighted one; ↵ or a click too, Esc
//! closes. The workspace keeps the list and routes the keys; this view
//! draws the list.

use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app::navigator::Place;
use crate::ui::*;
use strata_core::connection::Environment;

pub enum RecentEvent {
    Pick(Place),
    Dismiss,
}

/// A recent place with what its line shows.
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
    /// Opened with ⌃Tab: letting go of ⌃ picks the highlighted line.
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
                .flex()
                .items_center()
                .gap(px(10.))
                .w_full()
                .h(px(44.))
                .px(px(12.))
                .rounded(px(8.))
                .cursor_pointer()
                .when(on, |d| d.bg(c(ITEM_SEL)))
                .when(!on, |d| d.hover(|s| s.bg(c(ITEM_HOVER))))
                .child(led(env_color(card.environment), 8.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(text(card.connection.clone(), 13., STRONG).font_weight(FontWeight::MEDIUM).truncate())
                        .child(text(card.path.clone(), 12., SUBTLE).truncate()),
                )
                .child(text(card.environment.label(), 12., DIM).flex_none())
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
                    .w(px(400.))
                    .flex()
                    .flex_col()
                    .p(px(6.))
                    .rounded(px(16.))
                    .bg(c(MODAL))
                    .border_1()
                    .border_color(ca(0x17171A1F))
                    .shadow_2xl()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(lab("Recent places").px(px(12.)).pt(px(6.)).pb(px(6.)))
                    .children(cards),
            )
    }
}
