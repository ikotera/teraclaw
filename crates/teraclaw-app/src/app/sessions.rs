//! B セッション管理の描画: 検索欄・並べ替えの切り替え・区分の絞り込み・仮想化した一覧。
//! 左列の上端の帯（A の見出しと更新のボタン）もここで描く。

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::Input;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use teraclaw_core::aggregate::SortOrder;
use teraclaw_core::listing::{ListFacet, ListItem, short_title};

use super::chrome::{TAB_H, TEXT, TEXT_SMALL, state_icon};
use super::workspace::{ROW_H, Workspace};
use super::{Refresh, SetFacet, ToggleSort};
use crate::assets;
use crate::data::Conn;

impl Workspace {
    /// 左列の上端の帯（ほかの列のタブの帯と高さをそろえる。layout.svg では信号機の段）。
    pub(super) fn render_left_header(&self, cx: &mut Context<Self>) -> Div {
        let t = cx.theme().clone();
        h_flex()
            .h(px(TAB_H))
            .flex_none()
            .w_full()
            .px_2()
            .items_center()
            .border_b_1()
            .border_color(t.border)
            .child(
                div()
                    .flex_1()
                    .text_size(px(TEXT_SMALL + 1.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.muted_foreground)
                    .child("Overview"),
            )
            .child(
                div()
                    .id("refresh")
                    .p_1()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|s| s.bg(t.list_hover))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        window.dispatch_action(Box::new(Refresh), cx);
                        let _ = this;
                    }))
                    .child(
                        svg()
                            .path("icons/refresh-cw.svg")
                            .size(px(13.))
                            .text_color(t.muted_foreground),
                    ),
            )
    }

    /// B セッション管理。
    pub(super) fn render_sessions(&self, _window: &mut Window, cx: &mut Context<Self>) -> Div {
        let t = cx.theme().clone();
        let sort_label = match self.query.sort {
            SortOrder::Updated => "Updated",
            SortOrder::Project => "Project",
        };
        let sort_button = h_flex()
            .id("sort-toggle")
            .flex_none()
            .h(px(24.))
            .px_1p5()
            .gap_1()
            .items_center()
            .rounded_md()
            .border_1()
            .border_color(t.border)
            .bg(t.background)
            .cursor_pointer()
            .hover(|s| s.bg(t.list_hover))
            .text_size(px(TEXT_SMALL))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.on_toggle_sort(&ToggleSort, window, cx);
            }))
            .child(
                svg()
                    .path(assets::SORT)
                    .size(px(12.))
                    .text_color(t.muted_foreground),
            )
            .child(sort_label);

        let search = div().key_context("SearchBox").flex_1().min_w_0().child(
            Input::new(&self.search).small().cleanable(true).prefix(
                svg()
                    .path("icons/search.svg")
                    .size(px(13.))
                    .text_color(t.muted_foreground),
            ),
        );

        let mut chips = h_flex().flex_wrap().gap_0p5();
        for facet in ListFacet::ALL {
            let active = self.query.facet == facet;
            let n = self.view.facet_counts.get(facet);
            chips = chips.child(
                div()
                    .id(SharedString::from(format!("facet-{}", facet.label())))
                    .px_1()
                    .py_0p5()
                    .rounded_md()
                    .text_size(px(TEXT_SMALL))
                    .cursor_pointer()
                    .when(active, |d| d.bg(t.accent).text_color(t.accent_foreground))
                    .when(!active, |d| {
                        d.text_color(t.muted_foreground)
                            .hover(|s| s.bg(t.list_hover))
                    })
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.set_facet(&SetFacet { facet }, window, cx);
                    }))
                    // 件数は A に出すので、ここではアーカイブの数だけ添える
                    .child(if facet == ListFacet::Archived && n > 0 {
                        format!("{} {}", facet.short_label(), n)
                    } else {
                        facet.short_label().to_owned()
                    }),
            );
        }

        let toolbar = v_flex()
            .flex_none()
            .w_full()
            .px_2()
            .pt_2()
            .pb_1p5()
            .gap_1p5()
            .border_b_1()
            .border_color(t.border)
            .child(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .child(search)
                    .child(sort_button),
            )
            .child(chips);

        let body: AnyElement = if self.view.items.is_empty() {
            let conn_ok = self.snapshot.as_ref().is_some_and(|s| s.conn.is_ok());
            let msg = match &self.snapshot {
                None => "Loading…".to_owned(),
                Some(s) if !conn_ok && s.sessions.is_empty() => match &s.conn {
                    Conn::NoToken => "Cannot load sessions: token not set".into(),
                    c => format!("Not connected ({})", c.label()),
                },
                _ if !self.query.text.trim().is_empty() => "No sessions match your search".into(),
                _ => format!("No sessions in “{}”", self.query.facet.label()),
            };
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .p_4()
                .text_size(px(TEXT_SMALL + 1.0))
                .text_color(t.muted_foreground)
                .child(msg)
                .into_any_element()
        } else {
            uniform_list(
                "sessions",
                self.view.items.len(),
                cx.processor(|this, range: std::ops::Range<usize>, _window, cx| {
                    range
                        .map(|pos| this.render_item(pos, cx))
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.list_scroll)
            .flex_1()
            .into_any_element()
        };

        let count_line = h_flex()
            .flex_none()
            .px_2()
            .h(px(20.))
            .items_center()
            .border_t_1()
            .border_color(t.border)
            .text_size(px(TEXT_SMALL))
            .text_color(t.muted_foreground)
            .child(format!(
                "{} sessions{}",
                self.view.row_count,
                if self.view.overview.hidden_empty > 0 && self.query.facet != ListFacet::Archived {
                    format!(" ({} empty hidden)", self.view.overview.hidden_empty)
                } else {
                    String::new()
                }
            ));

        v_flex()
            .size_full()
            .child(toolbar)
            .child(
                v_flex()
                    .id("session-list")
                    .key_context("SessionList")
                    .track_focus(&self.list_focus)
                    .flex_1()
                    .min_h_0()
                    .child(body),
            )
            .child(count_line)
    }

    /// 一覧の1項目（見出しか行）。
    fn render_item(&self, pos: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme().clone();
        let Some(item) = self.view.items.get(pos) else {
            return div().h(px(ROW_H)).into_any_element();
        };
        let row_index = match item {
            ListItem::Header { label, count } => {
                return h_flex()
                    .id(("header", pos))
                    .h(px(ROW_H))
                    .w_full()
                    .px_2()
                    .pb_1()
                    .items_end()
                    .gap_1()
                    .border_b_1()
                    .border_color(t.border)
                    .child(
                        div()
                            .text_size(px(TEXT_SMALL + 1.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.foreground)
                            .truncate()
                            .child(label.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_SMALL))
                            .text_color(t.muted_foreground)
                            .child(format!("{count} sessions")),
                    )
                    .into_any_element();
            }
            ListItem::Row(i) => *i,
        };
        let Some(row) = self.rows.get(row_index) else {
            return div().h(px(ROW_H)).into_any_element();
        };
        let selected = self.selected_pos == Some(pos);
        let archived = self.is_archived_row(row_index);
        let time = row
            .session
            .updated_at
            .or(row.session.created_at)
            .map(|ts| ts.relative(self.now))
            .unwrap_or_default();
        let title = short_title(&row.session);
        let untitled = row
            .session
            .title
            .as_deref()
            .is_none_or(|s| s.trim().is_empty());
        let (bg, fg, muted) = if selected {
            (Some(t.list_active), t.foreground, t.muted_foreground)
        } else {
            (None, t.foreground, t.muted_foreground)
        };
        v_flex()
            .id(("row", pos))
            .h(px(ROW_H))
            .w_full()
            .px_2()
            .py_1()
            .gap_0p5()
            .justify_center()
            .border_b_1()
            .border_color(t.border.opacity(0.5))
            .when_some(bg, |d, bg| d.bg(bg))
            .when(selected, |d| {
                d.border_l_2().border_color(t.list_active_border)
            })
            .when(!selected, |d| d.hover(|s| s.bg(t.list_hover)))
            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                this.select_pos(pos);
                window.focus(&this.list_focus, cx);
                // ダブルクリックで C のタブに開く（承認待ちなら承認のカードへ移る）
                if ev.click_count() >= 2 {
                    this.open_row(pos, window, cx);
                }
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    this.open_context_menu(pos, ev.position, window, cx);
                }),
            )
            .child(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .child(state_icon(row.state, 12.0, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(TEXT))
                            .text_color(if untitled { muted } else { fg })
                            .child(title),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(TEXT_SMALL))
                            .text_color(muted)
                            .child(time),
                    ),
            )
            .child(
                h_flex()
                    .pl(px(18.))
                    .gap_1()
                    .text_size(px(TEXT_SMALL))
                    .text_color(muted)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(row.project_label().to_owned()),
                    )
                    .when(archived && self.query.facet != ListFacet::Archived, |d| {
                        d.child(div().flex_none().child("Archived"))
                    })
                    .child(
                        div()
                            .flex_none()
                            .child(format!("{} msgs", row.session.message_count)),
                    ),
            )
            .into_any_element()
    }
}
