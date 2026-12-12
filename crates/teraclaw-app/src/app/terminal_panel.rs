//! E ターミナルの区画（S4d）: タブの帯と、選んでいる端末。
//!
//! - タブで複数の端末を開く（Q20）。「＋」・File の「New Terminal」（⌃`）・端末の中の ⌘T で開く。
//!   起動フォルダは窓（`workspace.rs`）が決める（F で選んでいるフォルダ → 選んでいる会話の
//!   プロジェクト → ホーム）。
//! - 閉じる（タブの ×・⌘W）とき、シェル以外のプロセスが前面で動いていれば確認する。閉じると子の
//!   プロセスを止める（`teraclaw_terminal::Session::shutdown`）。
//! - 起動時にはシェルを起動しない（使うまで子のプロセスを持たない。省資源）。

use std::path::PathBuf;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use teraclaw_terminal::ShellSpec;

use super::chrome::{TAB_H, TEXT, TEXT_SMALL};
use super::terminal_view::{TerminalView, TerminalViewEvent};
use super::{NewTerminal, NewTerminalHere};

/// 窓へ知らせること。
pub enum TerminalPanelEvent {
    /// 新しい端末を開いてほしい（起動フォルダは窓が決める）。
    NewRequested,
}

impl EventEmitter<TerminalPanelEvent> for TerminalPanel {}

struct Tab {
    uid: u64,
    view: Entity<TerminalView>,
    _sub: Subscription,
}

pub struct TerminalPanel {
    tabs: Vec<Tab>,
    active: Option<usize>,
    next_uid: u64,
    /// シェルの指定（`TERACLAW_TERMINAL_SHELL`。無ければ利用者のログインシェル）。
    shell: Option<ShellSpec>,
    focus: FocusHandle,
}

impl TerminalPanel {
    pub fn new(shell: Option<ShellSpec>, cx: &mut Context<Self>) -> Self {
        Self {
            tabs: Vec::new(),
            active: None,
            next_uid: 1,
            shell,
            focus: cx.focus_handle(),
        }
    }

    fn shell_spec(&self) -> ShellSpec {
        self.shell.clone().unwrap_or_else(|| {
            teraclaw_terminal::login_shell(
                std::env::var("SHELL").ok().as_deref(),
                teraclaw_terminal::launch::DEFAULT_SHELLS,
            )
        })
    }

    /// `cwd` で新しい端末を開き、選んでフォーカスを置く。
    pub fn open(&mut self, cwd: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let opts = TerminalView::options(self.shell_spec(), cwd);
        let view = cx.new(|cx| TerminalView::new(opts, true, cx));
        self.open_view(view, window, cx);
    }

    /// 作った端末をタブに足し、選んでフォーカスを置く。
    pub fn open_view(
        &mut self,
        view: Entity<TerminalView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sub = cx.subscribe(&view, |_, _, ev: &TerminalViewEvent, cx| match ev {
            TerminalViewEvent::Changed => cx.notify(),
        });
        let uid = self.next_uid;
        self.next_uid += 1;
        self.tabs.push(Tab {
            uid,
            view: view.clone(),
            _sub: sub,
        });
        self.active = Some(self.tabs.len() - 1);
        let focus = view.read(cx).focus_handle().clone();
        window.focus(&focus, cx);
        cx.notify();
    }

    #[cfg(test)]
    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    pub fn active_view(&self) -> Option<Entity<TerminalView>> {
        self.active
            .and_then(|i| self.tabs.get(i))
            .map(|t| t.view.clone())
    }

    /// 前面でプロセスが動いている端末の数（閉じる・終了の確認）。
    pub fn busy_count(&self, cx: &App) -> usize {
        self.tabs
            .iter()
            .filter(|t| t.view.read(cx).is_busy())
            .count()
    }

    /// この区画（タブの帯か端末）にフォーカスがあるか。
    pub fn contains_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
            || self
                .tabs
                .iter()
                .any(|t| t.view.read(cx).focus_handle().contains_focused(window, cx))
    }

    fn activate(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if i >= self.tabs.len() {
            return;
        }
        self.active = Some(i);
        let view = self.tabs[i].view.clone();
        view.update(cx, |v, _| v.bell = false);
        let focus = view.read(cx).focus_handle().clone();
        window.focus(&focus, cx);
        cx.notify();
    }

    /// 選んでいるタブを閉じる（⌘W）。閉じる（または確認を出す）タブがあれば `true`。
    pub fn close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match self.active {
            Some(i) => {
                self.request_close(i, window, cx);
                true
            }
            None => false,
        }
    }

    /// タブを閉じる。前面でプロセスが動いていれば確認する。
    pub fn request_close(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(i) else { return };
        if !tab.view.read(cx).is_busy() {
            self.close(i, window, cx);
            return;
        }
        let uid = tab.uid;
        let answer = window.prompt(
            PromptLevel::Warning,
            "Close this terminal?",
            Some("A process is still running in this terminal. Closing it will terminate the process."),
            &[PromptButton::ok("Close"), PromptButton::cancel("Cancel")],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(0) = answer.await {
                let _ = this.update_in(cx, |this, window, cx| {
                    if let Some(i) = this.tabs.iter().position(|t| t.uid == uid) {
                        this.close(i, window, cx);
                    }
                });
            }
        })
        .detach();
    }

    fn close(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if i >= self.tabs.len() {
            return;
        }
        let tab = self.tabs.remove(i);
        tab.view.update(cx, |v, _| v.shutdown());
        self.active = if self.tabs.is_empty() {
            None
        } else {
            Some(match self.active {
                Some(a) if a > i => a - 1,
                Some(a) => a.min(self.tabs.len() - 1),
                None => 0,
            })
        };
        match self.active {
            Some(a) => self.activate(a, window, cx),
            None => window.focus(&self.focus, cx),
        }
        cx.notify();
    }

    fn on_new_terminal_here(
        &mut self,
        _: &NewTerminalHere,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 端末の中の ⌘T: 選んでいる端末と同じフォルダで開く
        match self.active_view() {
            Some(v) => {
                let cwd = v.read(cx).cwd().to_path_buf();
                self.open(cwd, window, cx);
            }
            None => cx.emit(TerminalPanelEvent::NewRequested),
        }
    }

    fn render_tab_bar(&self, cx: &mut Context<Self>) -> Div {
        let t = cx.theme().clone();
        let mut bar = h_flex()
            .h(px(TAB_H))
            .flex_none()
            .w_full()
            .bg(t.tab_bar)
            .border_b_1()
            .border_color(t.border)
            .overflow_hidden();
        for (i, tab) in self.tabs.iter().enumerate() {
            let active = self.active == Some(i);
            let v = tab.view.read(cx);
            let title = v.title();
            let bell = v.bell && !active;
            bar = bar.child(
                h_flex()
                    .id(("terminal-tab", tab.uid))
                    .h_full()
                    .min_w(px(56.))
                    .max_w(px(200.))
                    .flex_shrink(1.0)
                    .pl_2()
                    .pr_1()
                    .gap_1()
                    .items_center()
                    .border_r_1()
                    .border_color(t.border)
                    .cursor_pointer()
                    .text_size(px(TEXT_SMALL + 1.0))
                    .when(active, |d| {
                        d.bg(t.tab_active)
                            .text_color(t.tab_active_foreground)
                            .mb(px(-1.0))
                    })
                    .when(!active, |d| {
                        d.bg(t.tab)
                            .text_color(t.tab_foreground)
                            .hover(|s| s.bg(t.list_hover))
                    })
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.activate(i, window, cx);
                    }))
                    .when(bell, |d| {
                        d.child(div().flex_none().size(px(6.)).rounded_full().bg(t.warning))
                    })
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .child(
                        div()
                            .id(("terminal-tab-close", tab.uid))
                            .flex_none()
                            .p_0p5()
                            .rounded_sm()
                            .hover(|s| s.bg(t.muted))
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                this.request_close(i, window, cx);
                            }))
                            .child(
                                svg()
                                    .path("icons/close.svg")
                                    .size(px(10.))
                                    .text_color(t.muted_foreground),
                            ),
                    ),
            );
        }
        bar.child(
            div()
                .id("terminal-new")
                .flex_none()
                .h_full()
                .px_2()
                .flex()
                .items_center()
                .cursor_pointer()
                .hover(|s| s.bg(t.list_hover))
                .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                    cx.emit(TerminalPanelEvent::NewRequested);
                }))
                .child(
                    svg()
                        .path("icons/plus.svg")
                        .size(px(12.))
                        .text_color(t.muted_foreground),
                ),
        )
    }
}

impl Render for TerminalPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let body = match self.active_view() {
            Some(v) => div().flex_1().min_h_0().w_full().child(v),
            None => v_flex()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .gap_1()
                .text_color(t.muted_foreground)
                .child(div().text_size(px(TEXT)).child("No terminal open"))
                .child(
                    div()
                        .id("terminal-empty-new")
                        .px_2()
                        .py_0p5()
                        .rounded_md()
                        .border_1()
                        .border_color(t.border)
                        .cursor_pointer()
                        .text_size(px(TEXT_SMALL))
                        .hover(|s| s.bg(t.list_hover))
                        .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                            cx.emit(TerminalPanelEvent::NewRequested);
                        }))
                        .child("New Terminal  ⌃`"),
                ),
        };
        v_flex()
            .id("terminal-panel")
            .key_context("TerminalPanel")
            .track_focus(&self.focus)
            .size_full()
            .min_h_0()
            .on_action(cx.listener(Self::on_new_terminal_here))
            .on_action(cx.listener(|_, _: &NewTerminal, _, cx| {
                cx.emit(TerminalPanelEvent::NewRequested);
            }))
            .child(self.render_tab_bar(cx))
            .child(body)
    }
}

/// 閉じるときの確認（終了の保護）を、試験用の窓と本物の PTY で確かめる。
#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used)]
mod tests {
    // `use super::*` は gpui の `test` 属性まで取り込み、展開が止まるので個別に取り込む
    use super::TerminalPanel;
    use crate::app::terminal_view::TerminalView;
    use crate::app::terminal_view::gui_tests::{Dir, options};
    use gpui_kit::{AppContext as _, TestAppContext};
    use std::time::{Duration, Instant};
    use teraclaw_terminal::{Foreground, Session};

    #[gpui_kit::test]
    fn closing_a_busy_tab_asks_first_and_ends_the_process(cx: &mut TestAppContext) {
        let dir = Dir::new("panel");
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::app::terminal_view::bind_keys(cx);
        });
        let (panel, cx) = cx.add_window_view(|_, cx| TerminalPanel::new(None, cx));
        let opts = options(&dir);
        let view = panel.update_in(cx, |p, window, cx| {
            let v = cx.new(|cx| TerminalView::new(opts, false, cx));
            p.open_view(v.clone(), window, cx);
            v
        });
        let (shell, job) = view.read_with(cx, |v, _| {
            let s = v.session().unwrap();
            s.write_text("sleep 30\n");
            let until = Instant::now() + Duration::from_secs(15);
            loop {
                if let Foreground::Busy(pg) = s.foreground() {
                    break (s.child_pid(), pg);
                }
                assert!(
                    Instant::now() < until,
                    "sleep never became the foreground job"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        assert_eq!(panel.read_with(cx, |p, cx| p.busy_count(cx)), 1);

        // 取り消せば閉じない
        assert!(panel.update_in(cx, |p, window, cx| p.close_active(window, cx)));
        cx.run_until_parked();
        assert!(
            cx.has_pending_prompt(),
            "a busy terminal must ask before closing"
        );
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        assert_eq!(panel.read_with(cx, |p, _| p.tab_count()), 1);

        // 「Close」で閉じ、動いていたプロセスとシェルが終わる
        assert!(panel.update_in(cx, |p, window, cx| p.close_active(window, cx)));
        cx.run_until_parked();
        cx.simulate_prompt_answer("Close");
        cx.run_until_parked();
        assert_eq!(panel.read_with(cx, |p, _| p.tab_count()), 0);
        drop(view);
        assert!(Session::wait_gone(job as u32, Duration::from_secs(15)));
        assert!(Session::wait_gone(shell, Duration::from_secs(15)));

        // 何も動いていない端末は確認なしで閉じる
        let opts = options(&dir);
        let idle = panel.update_in(cx, |p, window, cx| {
            let v = cx.new(|cx| TerminalView::new(opts, false, cx));
            p.open_view(v.clone(), window, cx);
            v
        });
        idle.read_with(cx, |v, _| {
            let s = v.session().unwrap();
            let until = Instant::now() + Duration::from_secs(15);
            while s.foreground() != Foreground::Idle {
                assert!(Instant::now() < until, "the shell never became idle");
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        assert!(panel.update_in(cx, |p, window, cx| p.close_active(window, cx)));
        cx.run_until_parked();
        assert!(!cx.has_pending_prompt());
        assert_eq!(panel.read_with(cx, |p, _| p.tab_count()), 0);
    }
}
