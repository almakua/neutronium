use gpui::{
    AnyElement, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::*, px,
};
use regex::Regex;
use theme::Theme;

use crate::{
    actions::*,
    edit::Plan,
    find::{self, Matches, SearchOptions},
    history::EditKind,
    input::{LineInput, LineInputEvent},
    selection::{Selection, SelectionSet},
};

pub(crate) struct FindState {
    pub query: Entity<LineInput>,
    pub replace: Entity<LineInput>,
    pub show_replace: bool,
    pub options: SearchOptions,
    regex: Option<Regex>,
    pub matches: Matches,
    pub current: Option<usize>,
    // buffer version the matches were computed for
    version: u64,
    _subscriptions: Vec<Subscription>,
}

impl super::Editor {
    fn open_find(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.text(cx);
        let selected = {
            let s = self.selections.primary();
            let single_line = !text.text_for_range(s.range()).contains('\n');
            (!s.is_empty() && single_line).then(|| text.text_for_range(s.range()))
        };
        if self.find.is_none() {
            let query = cx.new(|cx| LineInput::new("LineInput FindQuery", "Find", cx));
            let replacement = cx.new(|cx| LineInput::new("LineInput FindReplace", "Replace", cx));
            let subscription = cx.subscribe(&query, |this, _, _: &LineInputEvent, cx| {
                this.find_changed(cx)
            });
            self.find = Some(FindState {
                query,
                replace: replacement,
                show_replace: false,
                options: SearchOptions::default(),
                regex: None,
                matches: Matches::default(),
                current: None,
                version: u64::MAX,
                _subscriptions: vec![subscription],
            });
        }
        let find = self.find.as_mut().unwrap();
        find.show_replace |= replace;
        let target = if replace && !find.query.read(cx).text().is_empty() && selected.is_none() {
            find.replace.clone()
        } else {
            find.query.clone()
        };
        let query = find.query.clone();
        if let Some(selected) = selected {
            query.update(cx, |q, cx| q.set_text(&selected, cx));
        } else {
            query.update(cx, |q, cx| q.select_all(cx));
        }
        window.focus(&gpui::Focusable::focus_handle(&target, cx));
        cx.notify();
    }

    pub(crate) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        window.focus(&self.focus_handle);
        cx.notify();
    }

    fn recompute_matches(&mut self, cx: &mut Context<Self>) {
        let text = self.text(cx);
        let version = self.buffer.read(cx).version();
        let Some(find) = self.find.as_mut() else {
            return;
        };
        let query = find.query.read(cx).text();
        find.regex = find::build(&query, find.options);
        find.matches.ranges = find
            .regex
            .as_ref()
            .map(|re| find::find_all(&text, re))
            .unwrap_or_default();
        find.version = version;
    }

    // the query or an option changed: search again and jump to the nearest match
    fn find_changed(&mut self, cx: &mut Context<Self>) {
        self.recompute_matches(cx);
        let from = self.selections.primary().start();
        let Some(find) = self.find.as_mut() else {
            return;
        };
        let ix = find.matches.next_from(from);
        self.select_match(ix, cx);
    }

    // after edits: keep the matches fresh without moving the selection
    pub(crate) fn refresh_find(&mut self, cx: &mut Context<Self>) {
        let version = self.buffer.read(cx).version();
        if self.find.as_ref().is_none_or(|f| f.version == version) {
            return;
        }
        self.recompute_matches(cx);
        let primary = self.selections.primary().range();
        if let Some(find) = self.find.as_mut() {
            find.current = find.matches.ranges.iter().position(|r| *r == primary);
        }
    }

    fn select_match(&mut self, ix: Option<usize>, cx: &mut Context<Self>) {
        let Some(find) = self.find.as_mut() else {
            return;
        };
        find.current = ix;
        if let Some(range) = ix.map(|i| find.matches.ranges[i].clone()) {
            self.set_selections(
                SelectionSet::single(Selection::new(range.start, range.end)),
                cx,
            );
        } else {
            cx.notify();
        }
    }

    fn find_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.refresh_find(cx);
        let primary = self.selections.primary();
        let Some(find) = self.find.as_ref() else {
            return;
        };
        let ix = if forward {
            find.matches.next_from(primary.end())
        } else {
            find.matches.prev_from(primary.start())
        };
        self.select_match(ix, cx);
    }

    fn replacement_for(
        &self,
        range: &std::ops::Range<usize>,
        cx: &Context<Self>,
    ) -> Option<String> {
        let find = self.find.as_ref()?;
        let re = find.regex.as_ref()?;
        let matched = self.buffer.read(cx).text().text_for_range(range.clone());
        let with = find.replace.read(cx).text();
        Some(find::replacement(re, &matched, &with, find.options))
    }

    fn replace_one(&mut self, cx: &mut Context<Self>) {
        self.refresh_find(cx);
        let primary = self.selections.primary().range();
        let current = self
            .find
            .as_ref()
            .and_then(|f| f.matches.ranges.iter().position(|r| *r == primary));
        let Some(ix) = current else {
            return self.find_step(true, cx);
        };
        let range = self.find.as_ref().unwrap().matches.ranges[ix].clone();
        let Some(new) = self.replacement_for(&range, cx) else {
            return;
        };
        let end = range.start + new.chars().count();
        self.apply_plan(
            Plan {
                edits: vec![(range, new)],
                selections: SelectionSet::single(Selection::cursor(end)),
                kind: EditKind::Other,
            },
            cx,
        );
        self.find_step(true, cx);
    }

    // every match in one undo step
    fn replace_all(&mut self, cx: &mut Context<Self>) {
        self.refresh_find(cx);
        let ranges = match self.find.as_ref() {
            Some(f) => f.matches.ranges.clone(),
            None => return,
        };
        let edits: Vec<_> = ranges
            .into_iter()
            .filter_map(|r| self.replacement_for(&r, cx).map(|new| (r, new)))
            .collect();
        if edits.is_empty() {
            return;
        }
        let plan = Plan::transformed(
            edits,
            &self.selections,
            crate::change::Bias::Before,
            EditKind::Other,
        );
        self.apply_plan(plan, cx);
    }

    fn toggle_option(&mut self, f: impl FnOnce(&mut SearchOptions), cx: &mut Context<Self>) {
        if let Some(find) = self.find.as_mut() {
            f(&mut find.options);
            self.find_changed(cx);
        }
    }

    fn switch_find_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(find) = self.find.as_ref().filter(|f| f.show_replace) else {
            return;
        };
        let to = if gpui::Focusable::focus_handle(&find.query, cx).is_focused(window) {
            find.replace.clone()
        } else {
            find.query.clone()
        };
        window.focus(&gpui::Focusable::focus_handle(&to, cx));
    }

    pub(crate) fn register_find_actions<E: InteractiveElement>(el: E, cx: &mut Context<Self>) -> E {
        el.on_action(cx.listener(|this, _: &Find, window, cx| this.open_find(false, window, cx)))
            .on_action(
                cx.listener(|this, _: &FindReplace, window, cx| this.open_find(true, window, cx)),
            )
            .on_action(cx.listener(|this, _: &FindNext, _, cx| this.find_step(true, cx)))
            .on_action(cx.listener(|this, _: &FindPrev, _, cx| this.find_step(false, cx)))
            .on_action(cx.listener(|this, _: &CloseFind, window, cx| this.close_find(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleCaseSensitive, _, cx| {
                this.toggle_option(|o| o.case_sensitive = !o.case_sensitive, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleWholeWord, _, cx| {
                this.toggle_option(|o| o.whole_word = !o.whole_word, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleRegex, _, cx| {
                this.toggle_option(|o| o.regex = !o.regex, cx)
            }))
            .on_action(cx.listener(|this, _: &ReplaceOne, _, cx| this.replace_one(cx)))
            .on_action(cx.listener(|this, _: &ReplaceAll, _, cx| this.replace_all(cx)))
            .on_action(cx.listener(|this, _: &SwitchFindField, window, cx| {
                this.switch_find_field(window, cx)
            }))
    }

    pub(crate) fn render_find_bar(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let find = self.find.as_ref()?;
        let query_text = find.query.read(cx).text();
        let status = if query_text.is_empty() {
            String::new()
        } else if find.regex.is_none() {
            "Invalid regex".to_string()
        } else if find.matches.ranges.is_empty() {
            "No results".to_string()
        } else {
            format!(
                "{} of {}",
                find.current
                    .map_or("?".to_string(), |c| (c + 1).to_string()),
                find.matches.ranges.len()
            )
        };

        let toggle = |id: &'static str,
                      label: &'static str,
                      on: bool,
                      cx: &mut Context<Self>,
                      f: fn(&mut SearchOptions)| {
            div()
                .id(id)
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .size(px(24.))
                .rounded(px(4.))
                .text_xs()
                .cursor_pointer()
                .text_color(if on { theme.fg } else { theme.muted_fg })
                .when(on, |d| d.bg(theme.selection))
                .hover(|s| s.bg(theme.hover))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_option(f, cx)))
                .child(label)
        };
        let button = |id: &'static str,
                      label: &'static str,
                      cx: &mut Context<Self>,
                      f: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            div()
                .id(id)
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .h(px(24.))
                .px_2()
                .rounded(px(4.))
                .text_xs()
                .cursor_pointer()
                .text_color(theme.muted_fg)
                .hover(|s| s.bg(theme.hover).text_color(theme.fg))
                .on_click(cx.listener(move |this, _, window, cx| f(this, window, cx)))
                .child(label)
        };

        let first_row = div()
            .flex()
            .items_center()
            .gap_1()
            .child(find.query.clone())
            .child(toggle(
                "find-case",
                "Aa",
                find.options.case_sensitive,
                cx,
                |o| o.case_sensitive = !o.case_sensitive,
            ))
            .child(toggle("find-word", "W", find.options.whole_word, cx, |o| {
                o.whole_word = !o.whole_word
            }))
            .child(toggle("find-regex", ".*", find.options.regex, cx, |o| {
                o.regex = !o.regex
            }))
            .child(
                div()
                    .flex_none()
                    .min_w(px(70.))
                    .px_2()
                    .text_xs()
                    .text_color(theme.muted_fg)
                    .child(status),
            )
            .child(button("find-prev", "↑", cx, |this, _, cx| {
                this.find_step(false, cx)
            }))
            .child(button("find-next", "↓", cx, |this, _, cx| {
                this.find_step(true, cx)
            }))
            .child(button("find-close", "×", cx, |this, window, cx| {
                this.close_find(window, cx)
            }));

        let second_row = find.show_replace.then(|| {
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(find.replace.clone())
                .child(button("replace-one", "Replace", cx, |this, _, cx| {
                    this.replace_one(cx)
                }))
                .child(button("replace-all", "All", cx, |this, _, cx| {
                    this.replace_all(cx)
                }))
        });

        Some(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .bg(theme.mantle)
                .border_b_1()
                .border_color(theme.surface0)
                .text_sm()
                .child(first_row)
                .children(second_row)
                .into_any_element(),
        )
    }
}
