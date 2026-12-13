//! 窓の部品: 状態の印、タブの帯、C〜F の空の枠、A オーバービュー、G ステータスバー。

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use teraclaw_core::capability::Feature;
use teraclaw_core::listing::ListFacet;
use teraclaw_core::state::SessionState;

use super::SetFacet;
use super::lsp_bridge::LspAction;
use super::workspace::Workspace;
use crate::assets;
use crate::data::Conn;

/// タブの帯の高さ。
pub const TAB_H: f32 = 32.0;
/// ステータスバーの高さ。
pub const STATUS_H: f32 = 24.0;
/// 本文の字の大きさ（macOS の標準 13pt）と、補助の字の大きさ。
pub const TEXT: f32 = 13.0;
pub const TEXT_SMALL: f32 = 11.0;

/// 状態の色（形は [`state_svg`]）。
pub fn state_color(state: SessionState, cx: &App) -> Hsla {
    let t = cx.theme();
    match state {
        SessionState::Running => t.info,
        SessionState::AwaitingApproval => t.warning,
        SessionState::Error => t.danger,
        SessionState::Completed => t.success,
        SessionState::Aborted | SessionState::Idle => t.muted_foreground,
    }
}

/// 状態の印の形（R-034: 色だけでなく形でも区別する）。
pub fn state_svg(state: SessionState) -> &'static str {
    match state {
        SessionState::Running => assets::STATE_RUNNING,
        SessionState::AwaitingApproval => assets::STATE_APPROVAL,
        SessionState::Error => assets::STATE_ERROR,
        SessionState::Completed => assets::STATE_COMPLETED,
        SessionState::Aborted => assets::STATE_ABORTED,
        SessionState::Idle => assets::STATE_IDLE,
    }
}

/// 状態の印（大きさ `size` px）。
pub fn state_icon(state: SessionState, size: f32, cx: &App) -> Svg {
    svg()
        .path(state_svg(state))
        .size(px(size))
        .flex_none()
        .text_color(state_color(state, cx))
}

/// 中身の無い区画の控えめな表示。
pub fn placeholder(title: &'static str, note: &'static str, cx: &App) -> Div {
    let t = cx.theme();
    v_flex()
        .flex_1()
        .min_h_0()
        .items_center()
        .justify_center()
        .gap_1()
        .text_color(t.muted_foreground)
        .child(div().text_size(px(TEXT)).child(title))
        .child(div().text_size(px(TEXT_SMALL)).opacity(0.8).child(note))
}

impl Workspace {
    /// A オーバービュー（全体の件数・gateway・枠の残量）。
    pub(super) fn render_overview(&self, cx: &mut Context<Self>) -> Div {
        let t = cx.theme().clone();
        let counts = self.view.facet_counts;
        let tile = |facet: ListFacet, state: SessionState, n: usize, cx: &mut Context<Self>| {
            let active = self.query.facet == facet;
            div()
                .id(SharedString::from(format!("tile-{}", facet.label())))
                .flex_1()
                .min_w_0()
                .px_2()
                .py_0p5()
                .rounded_md()
                .border_1()
                .border_color(if active { t.ring } else { t.border })
                .bg(t.background)
                .cursor_pointer()
                .hover(|s| s.bg(t.list_hover))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    // 承認待ちの件数を押すと、開いている会話の承認カードへ移る（承認待ちの受け皿）
                    if facet == ListFacet::AwaitingApproval && n > 0 {
                        this.jump_to_next_approval(window, cx);
                    }
                    let next = if this.query.facet == facet {
                        ListFacet::All
                    } else {
                        facet
                    };
                    this.set_facet(&SetFacet { facet: next }, window, cx);
                }))
                .child(
                    h_flex()
                        .gap_1()
                        .items_center()
                        .child(state_icon(state, 12.0, cx))
                        .child(
                            div()
                                .text_size(px(18.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if n > 0 {
                                    t.foreground
                                } else {
                                    t.muted_foreground
                                })
                                .child(n.to_string()),
                        ),
                )
                .child(
                    div()
                        .text_size(px(TEXT_SMALL))
                        .text_color(t.muted_foreground)
                        .truncate()
                        .child(facet.short_label()),
                )
        };
        let tiles = h_flex()
            .gap_1p5()
            .w_full()
            .child(tile(
                ListFacet::Running,
                SessionState::Running,
                counts.running,
                cx,
            ))
            .child(tile(
                ListFacet::AwaitingApproval,
                SessionState::AwaitingApproval,
                counts.awaiting_approval,
                cx,
            ))
            .child(tile(
                ListFacet::Error,
                SessionState::Error,
                counts.error,
                cx,
            ));

        // gateway の状態と版
        let (conn, info) = match &self.snapshot {
            Some(s) => (s.conn.clone(), s.info.clone()),
            None => (Conn::Connecting, None),
        };
        let gateway_text: SharedString = match (&conn, &info) {
            (Conn::Demo, _) => "Demo (no gateway)".into(),
            (Conn::Connected, Some(i)) => format!(
                "{} {}{}",
                kind_label(&i.kind),
                i.version
                    .clone()
                    .unwrap_or_else(|| "unknown version".into()),
                if i.version_tested {
                    ""
                } else {
                    " (unverified version)"
                }
            )
            .into(),
            (Conn::Connected, None) => "Connected".into(),
            (c, _) => c.label().into(),
        };
        let gateway = h_flex()
            .gap_1()
            .items_center()
            .text_size(px(TEXT_SMALL))
            .text_color(t.muted_foreground)
            .child(conn_dot(&conn, cx))
            .child(div().flex_none().child("gateway"))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(t.foreground)
                    .child(gateway_text),
            );

        // 枠の残量（機能の問い合わせで出し方を決める）
        let quota_supported = self
            .snapshot
            .as_ref()
            .is_some_and(|s| s.caps.has(Feature::QuotaRemaining));
        let quota: AnyElement = match self.snapshot.as_ref().and_then(|s| s.quota.clone()) {
            Some(Ok(report)) if quota_supported && !report.windows.is_empty() => {
                // 1 行に並べる（狭い窓でも A に収まるように）: 枠 5時間 ▬▬ 42%  週 ▬ 18%
                let mut line = h_flex()
                    .gap_1()
                    .w_full()
                    .items_center()
                    .text_size(px(TEXT_SMALL))
                    .text_color(t.muted_foreground)
                    .child(div().flex_none().child("Quota"));
                for w in report.windows.into_iter().take(3) {
                    let frac = w.used_fraction.unwrap_or(0.0).clamp(0.0, 1.0) as f32;
                    let color = if frac >= 0.9 {
                        t.danger
                    } else if frac >= 0.7 {
                        t.warning
                    } else {
                        t.info
                    };
                    line = line
                        .child(div().ml_1().flex_none().child(w.name))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(16.))
                                .h(px(5.))
                                .rounded_full()
                                .bg(t.muted)
                                .child(div().h_full().rounded_full().bg(color).w(relative(frac))),
                        )
                        .child(div().flex_none().child(match w.used_fraction {
                            Some(f) => format!("{:.0}%", f * 100.0),
                            None => "—".into(),
                        }));
                }
                line.into_any_element()
            }
            Some(Err(e)) => small_line("Quota", "Unavailable", Some(e), &t).into_any_element(),
            _ => small_line("Quota", "Not supported", None, &t).into_any_element(),
        };

        v_flex()
            .size_full()
            .px_2()
            .py_1p5()
            .gap_1p5()
            .overflow_hidden()
            .child(tiles)
            .child(gateway)
            .children(conn.offer_pairing().then(|| {
                use gpui_kit::component::{Disableable as _, Sizable as _, button::Button};
                Button::new("overview-pair-gateway")
                    .label("Pair with Gateway…")
                    .small()
                    .disabled(self.auth_busy)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.on_pair_gateway(&super::PairWithGateway, window, cx)
                    }))
            }))
            .child(quota)
    }

    /// G ステータスバー（接続の状態・選択中の会話のプロジェクト・版）。
    pub(super) fn render_status_bar(&self, cx: &mut Context<Self>) -> Div {
        let t = cx.theme().clone();
        let conn = self
            .snapshot
            .as_ref()
            .map(|s| s.conn.clone())
            .unwrap_or(Conn::Connecting);
        let mut left = h_flex()
            .gap_1()
            .items_center()
            .min_w_0()
            .child(conn_dot(&conn, cx))
            .child(div().flex_none().child(conn.label()));
        if let Some(n) = &self.notice {
            left = left.child(
                div()
                    .ml_2()
                    .min_w_0()
                    .truncate()
                    .text_color(t.foreground)
                    .child(n.clone()),
            );
        } else if let Some(d) = conn.detail().filter(|_| !conn.is_ok()) {
            left = left.child(div().ml_2().min_w_0().truncate().child(d));
        }
        let selected = self.selected_row().map(|r| {
            (
                r.project_label().to_owned(),
                teraclaw_core::listing::short_title(&r.session),
            )
        });
        let center = match selected {
            Some((project, title)) => h_flex()
                .gap_1()
                .min_w_0()
                .child(div().flex_none().child("Project:"))
                .child(div().flex_none().text_color(t.foreground).child(project))
                .child(div().min_w_0().truncate().child(format!("— {title}"))),
            None => h_flex().child("No session selected"),
        };
        h_flex()
            .h(px(STATUS_H))
            .flex_none()
            .w_full()
            .px_2()
            .gap_3()
            .items_center()
            .bg(t.status_bar)
            .border_t_1()
            .border_color(t.status_bar_border)
            .text_size(px(TEXT_SMALL))
            .text_color(t.muted_foreground)
            .child(div().flex_1().min_w_0().flex().child(left))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .justify_center()
                    .child(center),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_3()
                    .justify_end()
                    .when_some(
                        self.files.read(cx).active_branch(),
                        |d, (b, ahead, behind)| {
                            // 選んでいるフォルダのタブのリポジトリのブランチ（S4b）
                            d.child(
                                h_flex()
                                    .flex_none()
                                    .min_w_0()
                                    .gap_1()
                                    .items_center()
                                    .child(
                                        svg()
                                            .path("icons/git-branch.svg")
                                            .size(px(11.))
                                            .flex_none()
                                            .text_color(t.muted_foreground),
                                    )
                                    .child(div().max_w(px(160.)).truncate().child(b))
                                    .when(ahead + behind > 0, |d| {
                                        d.child(
                                            div().flex_none().child(format!("↑{ahead} ↓{behind}")),
                                        )
                                    }),
                            )
                        },
                    )
                    .when_some(self.editor.read(cx).status(cx), |d, st| {
                        // 選んでいるエディタのタブ: カーソルの行・桁、改行コード、言語
                        d.child(
                            div()
                                .flex_none()
                                .text_color(t.foreground)
                                .child(format!("Ln {}, Col {}", st.line, st.column)),
                        )
                        .child(div().flex_none().child(st.line_ending))
                        .child(div().flex_none().child(st.language))
                        // 言語サーバー（S4e）: 名前と状態。未導入・落ちた・許可していないときは注意の色で、押すと起動し直す・許可の確認
                        .when_some(st.lsp, |d, l| {
                            let color = if l.problem {
                                t.warning
                            } else {
                                t.muted_foreground
                            };
                            let tip = l.tooltip.clone();
                            d.child(
                                div()
                                    .id("lsp-status")
                                    .flex_none()
                                    .max_w(px(220.))
                                    .truncate()
                                    .text_color(color)
                                    .child(l.text)
                                    .tooltip(move |window, cx| {
                                        gpui_kit::component::tooltip::Tooltip::new(tip.clone())
                                            .build(window, cx)
                                    })
                                    .when(l.action != LspAction::None, |d| {
                                        d.cursor_pointer().on_click(cx.listener(
                                            |this, _, window, cx| {
                                                this.editor.update(cx, |e, cx| {
                                                    e.language_server_clicked(window, cx)
                                                });
                                            },
                                        ))
                                    }),
                            )
                        })
                        .when(st.read_only, |d| {
                            d.child(div().flex_none().child("Read-only"))
                        })
                    })
                    .child(
                        div()
                            .flex_none()
                            .child(format!("v{}", teraclaw_core::VERSION)),
                    ),
            )
    }
}

fn kind_label(kind: &str) -> String {
    match kind {
        "zeroclaw" => "ZeroClaw".into(),
        "hermes" => "Hermes".into(),
        other => other.to_owned(),
    }
}

/// 接続の状態の小さな丸（緑・灰・赤）。形も変える（接続済み＝塗り、それ以外＝白抜き・×）。
pub fn conn_dot(conn: &Conn, cx: &App) -> Svg {
    let t = cx.theme();
    let (path, color) = match conn {
        Conn::Connected | Conn::Demo => (assets::STATE_RUNNING, t.success),
        Conn::Connecting => (assets::STATE_IDLE, t.muted_foreground),
        Conn::Offline(_) | Conn::NoToken => (assets::STATE_IDLE, t.warning),
        Conn::AuthFailed | Conn::ConfigError(_) | Conn::CredentialError(_) => {
            (assets::STATE_ERROR, t.danger)
        }
    };
    svg().path(path).size(px(9.)).flex_none().text_color(color)
}

fn small_line(
    label: &'static str,
    value: &'static str,
    detail: Option<String>,
    t: &gpui_kit::component::theme::Theme,
) -> Div {
    h_flex()
        .gap_1()
        .text_size(px(TEXT_SMALL))
        .text_color(t.muted_foreground)
        .child(div().flex_none().child(label))
        .child(div().flex_none().opacity(0.8).child(value))
        .when_some(detail, |d, e| {
            d.child(div().min_w_0().truncate().opacity(0.7).child(e))
        })
}
