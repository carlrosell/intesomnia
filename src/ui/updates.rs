//! Update state for the title bar's update button and the Software update
//! dialog. The checking, downloading and installing is in [`crate::update`].

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    progress::Progress,
    spinner::Spinner,
    v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, IntoElement as _,
    ParentElement as _, SharedString, Styled as _, Task, Window, div, px,
};

use super::gold;
use crate::http::format_size;
use crate::update::{self, CAN_INSTALL, Prefs, Release};

pub enum State {
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    Installing {
        release: Release,
        done: Arc<AtomicU64>,
        verifying: Arc<AtomicBool>,
    },
    Restarting,
    Failed {
        message: SharedString,
        release: Option<Release>,
    },
}

pub struct Updates {
    state: State,
    prefs: Prefs,
    work: Option<Task<()>>,
    ticker: Option<Task<()>>,
}

fn test_mode() -> Option<String> {
    std::env::var("INTESOMNIA_TEST_UPDATE").ok()
}

impl Updates {
    /// Starts the daily check when it is due.
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            state: State::Idle,
            prefs: update::load_prefs(),
            work: None,
            ticker: None,
        };
        let test = test_mode();
        if test.is_some() || this.prefs.check_due() {
            this.check(test.as_deref() == Some("manual"), cx);
        }
        this
    }

    /// The newer release on offer, if any.
    pub fn pending(&self) -> Option<&Release> {
        match &self.state {
            State::Available(release)
            | State::Installing { release, .. }
            | State::Failed {
                release: Some(release),
                ..
            } => Some(release),
            _ => None,
        }
    }

    fn busy(&self) -> bool {
        matches!(
            self.state,
            State::Checking | State::Installing { .. } | State::Restarting
        )
    }

    pub fn check(&mut self, manual: bool, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.state = State::Checking;
        cx.notify();
        self.work = Some(cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async { update::check() }).await;
            this.update(cx, |this, cx| {
                if result.is_ok() {
                    this.prefs.last_check = update::now();
                    update::save_prefs(&this.prefs);
                }
                this.state = match result {
                    Ok(Some(release)) => State::Available(release),
                    Ok(None) if manual => State::UpToDate,
                    Err(err) if manual => State::Failed {
                        message: format!("{err:#}").into(),
                        release: None,
                    },
                    // A failed automatic check stays quiet; the next launch
                    // tries again.
                    _ => State::Idle,
                };
                cx.notify();
                if test_mode().as_deref() == Some("install") {
                    this.install(cx);
                }
            })
            .ok();
        }));
    }

    pub fn install(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let Some(release) = self.pending().cloned() else {
            return;
        };
        let done = Arc::new(AtomicU64::new(0));
        let verifying = Arc::new(AtomicBool::new(false));
        self.state = State::Installing {
            release: release.clone(),
            done: done.clone(),
            verifying: verifying.clone(),
        };
        cx.notify();

        // Redraw the progress while the download runs.
        self.ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                let installing = this
                    .update(cx, |this, cx| {
                        cx.notify();
                        matches!(this.state, State::Installing { .. })
                    })
                    .unwrap_or(false);
                if !installing {
                    break;
                }
            }
        }));

        self.work = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn({
                    let release = release.clone();
                    async move {
                        update::install(&release, &done, || {
                            verifying.store(true, Ordering::Relaxed)
                        })
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                this.state = match result.and_then(|app| update::relaunch(&app)) {
                    Ok(()) => {
                        // The new copy opens once this one has quit and saved.
                        cx.quit();
                        State::Restarting
                    }
                    Err(err) => State::Failed {
                        message: format!("{err:#}").into(),
                        release: Some(release),
                    },
                };
                cx.notify();
            })
            .ok();
        }));
    }

    fn set_check_daily(&mut self, on: bool, cx: &mut Context<Self>) {
        self.prefs.check_daily = on;
        update::save_prefs(&self.prefs);
        cx.notify();
    }
}

/// Open the Software update dialog. It follows the update's progress live.
pub fn open_dialog(updates: Entity<Updates>, window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, move |dialog, _, cx| {
        let this = updates.read(cx);
        dialog
            .title("Software update")
            .w(px(500.))
            .child(body(this, cx))
            .footer(footer(&updates, this))
    });
}

fn heading(text: impl Into<SharedString>) -> gpui_kit::Div {
    div()
        .text_base()
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

fn body(this: &Updates, cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let current = update::current_version();
    let note = |text: String| div().text_sm().text_color(muted).child(text);
    let column = v_flex().gap_1p5().min_h(px(72.)).justify_center();
    match &this.state {
        State::Idle | State::Checking => column
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(Spinner::new().color(gold(cx)))
                    .child(heading("Checking for updates")),
            )
            .child(note(format!("You have Intesomnia {current}.")))
            .into_any_element(),
        State::UpToDate => column
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(Icon::new(IconName::CircleCheck).text_color(cx.theme().success))
                    .child(heading("You're up to date")),
            )
            .child(note(format!(
                "Intesomnia {current} is the latest version."
            )))
            .into_any_element(),
        State::Available(release) => column
            .child(heading(format!(
                "Intesomnia {} is available",
                release.version
            )))
            .child(note(if CAN_INSTALL {
                format!(
                    "You have {current}. The update is {} and installs in place; Intesomnia reopens with your workspace as it was.",
                    format_size(release.asset_size as usize)
                )
            } else {
                format!(
                    "You have {current}. Download the new version from the release page and run its install.sh, as before."
                )
            }))
            .into_any_element(),
        State::Installing {
            release,
            done,
            verifying,
        } => {
            let verifying = verifying.load(Ordering::Relaxed);
            let done = done.load(Ordering::Relaxed);
            let total = release.asset_size.max(1);
            column
                .gap_2()
                .child(heading(if verifying {
                    "Checking the signature".to_string()
                } else {
                    format!("Downloading Intesomnia {}", release.version)
                }))
                .child(
                    Progress::new("update-progress")
                        .color(gold(cx))
                        .loading(verifying)
                        .value(done as f32 / total as f32 * 100.),
                )
                .child(note(if verifying {
                    "Making sure the download comes from Intesomnia's developer.".into()
                } else {
                    format!(
                        "{} of {}",
                        format_size(done as usize),
                        format_size(release.asset_size as usize)
                    )
                }))
                .into_any_element()
        }
        State::Restarting => column
            .child(heading("Restarting Intesomnia"))
            .into_any_element(),
        State::Failed { message, release } => column
            .child(
                heading(if release.is_some() {
                    "The update didn't install"
                } else {
                    "Couldn't check for updates"
                })
                .text_color(cx.theme().danger),
            )
            .child(note(message.to_string()))
            .into_any_element(),
    }
}

fn footer(updates: &Entity<Updates>, this: &Updates) -> AnyElement {
    let daily = {
        let updates = updates.clone();
        Checkbox::new("update-daily")
            .label("Check every day")
            .checked(this.prefs.check_daily)
            .on_click(move |checked, _, cx| {
                updates.update(cx, |this, cx| this.set_check_daily(*checked, cx))
            })
    };
    let close = Button::new("update-close")
        .label("Close")
        .on_click(|_, window, cx| window.close_dialog(cx));
    let check = {
        let updates = updates.clone();
        move |id: &'static str, label: &'static str| {
            let updates = updates.clone();
            Button::new(id)
                .label(label)
                .on_click(move |_, _, cx| updates.update(cx, |this, cx| this.check(true, cx)))
        }
    };
    let page = this.pending().map(|release| release.page.clone());
    let whats_new = page.clone().map(|page| {
        Button::new("update-notes")
            .icon(IconName::ExternalLink)
            .label(if CAN_INSTALL {
                "What's new"
            } else {
                "Release page"
            })
            .ghost()
            .on_click(move |_, _, cx| cx.open_url(&page))
    });
    let install = {
        let updates = updates.clone();
        move |label: &'static str| {
            let updates = updates.clone();
            Button::new("update-install")
                .label(label)
                .primary()
                .on_click(move |_, _, cx| updates.update(cx, |this, cx| this.install(cx)))
        }
    };

    let actions = h_flex().gap_2().items_center();
    let actions = match &this.state {
        State::Available(_) if CAN_INSTALL => actions
            .children(whats_new)
            .child(close)
            .child(install("Install and restart")),
        State::Available(_) => actions.child(close).children(page.map(|page| {
            Button::new("update-download")
                .icon(IconName::ExternalLink)
                .label("Download")
                .primary()
                .on_click(move |_, _, cx| cx.open_url(&page))
        })),
        State::Failed {
            release: Some(_), ..
        } if CAN_INSTALL => actions
            .children(whats_new)
            .child(close)
            .child(install("Try again")),
        State::Failed { .. } | State::UpToDate | State::Idle => actions
            .child(check("update-check", "Check again"))
            .child(close.primary()),
        State::Checking | State::Installing { .. } | State::Restarting => actions.child(close),
    };
    h_flex()
        .w_full()
        .justify_between()
        .items_center()
        .child(daily.small())
        .child(actions)
        .into_any_element()
}
