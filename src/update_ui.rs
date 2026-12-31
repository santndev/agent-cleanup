use crate::{primary_button, size, update};
use eframe::egui;
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::Duration,
};

#[derive(Default)]
pub struct PortableUpdate {
    check_rx: Option<Receiver<Result<Option<update::Offer>, String>>>,
    install_rx: Option<Receiver<Result<PathBuf, String>>>,
    offer: Option<update::Offer>,
    automatic: bool,
    pub health: Option<PathBuf>,
    first_frame: bool,
}
impl PortableUpdate {
    pub fn check(&mut self, automatic: bool) {
        if self.check_rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.automatic = automatic;
        self.check_rx = Some(rx);
        thread::spawn(move || {
            let _ = tx.send(update::check());
        });
    }
    pub fn acknowledge(&mut self, ctx: &egui::Context) {
        if self.health.is_some() {
            if self.first_frame {
                if let Some(marker) = self.health.take() {
                    let _ = update::acknowledge_start(&marker);
                }
            } else {
                self.first_frame = true;
                ctx.request_repaint();
            }
        }
    }
    pub fn poll_and_show(&mut self, ctx: &egui::Context, status: &mut String, idle: bool) -> bool {
        if let Some(rx) = &self.check_rx {
            match rx.try_recv() {
                Ok(result) => {
                    self.check_rx = None;
                    match result {
                        Ok(Some(offer)) => self.offer = Some(offer),
                        Ok(None) if !self.automatic => {
                            *status = "You have the latest version.".into()
                        }
                        Err(error) if !self.automatic => *status = error,
                        _ => {}
                    }
                }
                Err(TryRecvError::Disconnected) => self.check_rx = None,
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(200)),
            }
        }
        if let Some(rx) = &self.install_rx {
            match rx.try_recv() {
                Ok(Ok(_)) => {
                    self.install_rx = None;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Ok(Err(error)) => {
                    self.install_rx = None;
                    *status = format!("Update failed: {error}. Previous version is available.");
                }
                Err(TryRecvError::Disconnected) => {
                    self.install_rx = None;
                    *status = "Update interrupted. Previous version is available.".into();
                }
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(200)),
            }
        }
        if idle {
            if let Some(offer) = self.offer.clone() {
                let mut confirm = false;
                let mut cancel = false;
                egui::Window::new("Portable update available")
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                    .show(ctx, |ui| {
                        ui.set_width(420.);
                        ui.heading(format!(
                            "{} to {}",
                            env!("CARGO_PKG_VERSION"),
                            &offer.tag[1..]
                        ));
                        ui.label(format!(
                            "Download from GitHub Releases - {}",
                            size(offer.size)
                        ));
                        ui.label("SHA-256 and release identity will be checked before launch.");
                        ui.label(
                            "The current EXE stays available if the new version fails to start.",
                        );
                        ui.hyperlink_to(
                            "Release notes",
                            format!(
                                "https://github.com/santndev/agent-cleanup/releases/tag/{}",
                                offer.tag
                            ),
                        );
                        ui.separator();
                        ui.horizontal(|ui| {
                            cancel = ui.button("Later").clicked();
                            confirm = ui
                                .add(primary_button("Download and update", true))
                                .clicked();
                        });
                    });
                if cancel {
                    self.offer = None;
                }
                if confirm {
                    self.offer = None;
                    *status = "Downloading and verifying update...".into();
                    let (tx, rx) = mpsc::channel();
                    self.install_rx = Some(rx);
                    thread::spawn(move || {
                        let _ = tx.send(update::download_and_launch(offer));
                    });
                }
            }
        }
        self.install_rx.is_some()
            || (idle && self.offer.is_some())
            || (self.check_rx.is_some() && !self.automatic)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_confirmation_requires_user_action() {
        for dark in [true, false] {
            let ctx = egui::Context::default();
            crate::theme(&ctx, dark);
            let mut state = PortableUpdate {
                offer: Some(update::Offer {
                    tag: "v0.2.0-beta.99".into(),
                    digest: format!("sha256:{}", "a".repeat(64)),
                    size: 8 * 1024 * 1024,
                    prerelease: true,
                }),
                ..Default::default()
            };
            let mut status = String::new();
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(820., 480.));
            let mut render = |events, idle| {
                ctx.run(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        events,
                        ..Default::default()
                    },
                    |ctx| {
                        state.poll_and_show(ctx, &mut status, idle);
                    },
                )
            };
            let _ = render(vec![], false);
            let _ = render(vec![], true);
            let output = render(vec![], true);
            let find = |label: &str| {
                output
                    .shapes
                    .iter()
                    .find_map(|shape| {
                        if let egui::Shape::Text(text) = &shape.shape {
                            if text.galley.text() == label {
                                return Some(text.visual_bounding_rect());
                            }
                        }
                        None
                    })
                    .unwrap_or_else(|| panic!("Missing {label}"))
            };
            assert!(screen.contains_rect(find("Download and update")));
            let later = find("Later").center();
            let _ = render(
                vec![
                    egui::Event::PointerMoved(later),
                    egui::Event::PointerButton {
                        pos: later,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                true,
            );
            let _ = render(
                vec![egui::Event::PointerButton {
                    pos: later,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                true,
            );
            assert!(state.offer.is_none(), "Later should dismiss the offer");
            assert!(
                state.install_rx.is_none(),
                "Later must not start installation"
            );
        }
    }
}
