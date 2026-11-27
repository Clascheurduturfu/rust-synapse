//! About page: version, engine status, honest limitations, full aggregated log.

use egui::{Color32, RichText, Ui};

use crate::app::RustSynapseApp;
use crate::theme::*;
use crate::ui::title_bar::remapping_status;
use crate::ui::widgets::{self, Btn, Chip};
use crate::updater::{UpdateChannel, UpdateStatus};

pub fn show(app: &mut RustSynapseApp, ui: &mut Ui) {
    widgets::page_header(ui, "About & Diagnostics", "Open-source Razer Synapse recreation, written in Rust", |_| {});

    let (status_col, status_text, _) = remapping_status(app);
    let razer_devs: Vec<rsyn_core::Device> = app.razer_devices().into_iter().cloned().collect();

    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        widgets::card(ui, |ui| {
            ui.label(
                RichText::new("RUST SYNAPSE")
                    .font(font_heading(22.0))
                    .extra_letter_spacing(2.0)
                    .color(TEXT_STRONG),
            );
            ui.label(widgets::dim(format!("rust-synapse binary · v{}", env!("CARGO_PKG_VERSION"))));
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                widgets::status_dot_text(ui, status_col, &status_text, false);
                widgets::chip(ui, Chip::Muted, &app.engine.label());
                let n = razer_devs.len();
                widgets::status_dot_text(ui, if n > 0 { ACCENT } else { TEXT_MUTED }, &format!("{n} Razer device(s)"), false);
            });
        });
        ui.add_space(14.0);
        show_updates_card(app, ui);
        ui.add_space(14.0);

        widgets::card(ui, |ui| {
            widgets::card_header(ui, "Connected Hardware", "Firmware revisions and serial numbers", |_| {});
            if razer_devs.is_empty() {
                ui.label(widgets::dim("No Razer devices detected."));
            } else {
                ui.spacing_mut().item_spacing.y = 6.0;
                for d in &razer_devs {
                    let probe = app.probe_of(&d.id).cloned();
                    egui::Frame::new()
                        .fill(BG_APP)
                        .corner_radius(R_CONTROL)
                        .stroke(egui::Stroke::new(1.0, STROKE))
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(crate::app::sanitize_ascii(&d.name)).font(font_semibold(13.0)).color(TEXT_STRONG));
                                match &probe {
                                    None => {
                                        widgets::status_dot_text(ui, TEXT_MUTED, "Probing...", false);
                                    }
                                    Some(p) if !p.opened => {
                                        widgets::status_dot_text(ui, TEXT_MUTED, "Host remap only", false);
                                    }
                                    Some(p) => {
                                        if let Some(b) = p.battery_pct {
                                            widgets::status_dot_text(ui, if b > 20 { ACCENT } else { DANGER }, &format!("Battery {b}%"), false);
                                        } else if d.kind == rsyn_core::DeviceKind::Headset {
                                            widgets::status_dot_text(ui, WARN, "Standby", false);
                                        } else {
                                            widgets::status_dot_text(ui, ACCENT, "Connected", false);
                                        }
                                        if let Some(fw) = &p.firmware {
                                            widgets::chip_mono(ui, Chip::Muted, &format!("fw {fw}"));
                                        }
                                        if let Some(s) = &p.serial {
                                            widgets::chip_mono(ui, Chip::Muted, &format!("S/N {s}"));
                                        }
                                    }
                                }
                            });
                        });
                }
            }
        });
        ui.add_space(14.0);

        widgets::two_columns(
            ui,
            &mut (),
            0.5,
            14.0,
            |_, ui| {
                bullet_card(ui, "Live Features", ACCENT, "+", &[
                    "Device enumeration via rsyn-core (HID scan, parent grouping, Razer PID registry)",
                    "Vendor protocol controls: Huntsman V2 (on-board profiles/key remaps + Gaming Mode + DPI/polling/lighting), Naga Trinity (OBM profiles/buttons + DPI/polling/lighting), Viper Mini, Nari Ultimate",
                    "Global low-level input hook remapping & macro playback via rsyn-input",
                    "Unified on-board hardware slots (with real UTF-8 ProfileNameStructure names) & PC profiles (%APPDATA%\\RustSynapse)",
                ]);
            },
            |_, ui| {
                bullet_card(ui, "Honest Limitations", WARN, "!", &[
                    "Windows denies user-mode writes to keyboard/mouse top-level collections — on-device remap applies only where a vendor interface grants access; OS-level hooks handle the rest.",
                    "Low-level hooks do not fire on the Windows secure desktop (UAC prompts) and cannot remap elevated windows from an unelevated process.",
                    "Games reading DirectInput / Raw Input directly may observe un-suppressed events.",
                    "Slot 1 is hardware's read-only factory Default; 0x05/0x8C slot color readback isn't echoed by Trinity/Huntsman V2, so standard Synapse slot badge colors are shown.",
                ]);
            },
        );
        ui.add_space(14.0);
        widgets::card(ui, |ui| {
            widgets::card_header(ui, "Activity Log", "Newest first · repeated identical messages are aggregated", |_| {});
            crate::ui::dashboard::log_lines(app, ui, 260.0);
        });
    });
}

fn show_updates_card(app: &mut RustSynapseApp, ui: &mut Ui) {
    let channel = app.updater.prefs.channel;
    let check_on_launch = app.updater.prefs.check_on_launch;
    let in_flight = app.updater.in_flight;
    let releases_url = app.updater.config.releases_page_url();
    let status = app.updater.status.clone();
    let critical_why = app.critical_activity_reason();

    let mut switch_chan: Option<UpdateChannel> = None;
    let mut trigger_check = false;
    let mut trigger_install: Option<crate::updater::ReleaseCandidate> = None;
    let mut new_launch_check = check_on_launch;

    widgets::card(ui, |ui| {
        widgets::card_header(
            ui,
            "Software Updates",
            "GitHub Releases · verified SHA-256 + automatic rollback",
            |ui| {
                ui.horizontal(|ui| {
                    for ch in [UpdateChannel::Stable, UpdateChannel::Preview] {
                        let active = channel == ch;
                        let kind = if active { Btn::Primary } else { Btn::Secondary };
                        if widgets::btn_small(ui, kind, ch.label())
                            .on_hover_text(ch.description())
                            .clicked()
                        {
                            switch_chan = Some(ch);
                        }
                    }
                });
            },
        );

        ui.horizontal_wrapped(|ui| {
            widgets::chip_mono(ui, Chip::Muted, &format!("Installed v{}", env!("CARGO_PKG_VERSION")));
            widgets::chip(
                ui,
                if channel == UpdateChannel::Preview { Chip::Warn } else { Chip::Ok },
                channel.description(),
            );
        });
        ui.add_space(8.0);

        ui.horizontal_wrapped(|ui| {
            if widgets::btn_enabled(ui, !in_flight, Btn::Secondary, if in_flight { "Working..." } else { "Check for Updates" }).clicked() {
                trigger_check = true;
            }
            if widgets::btn(ui, Btn::Ghost, "View Releases").clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(&releases_url));
            }
            ui.checkbox(&mut new_launch_check, "Check automatically once a day on launch");
        });
        ui.add_space(8.0);

        match status {
            UpdateStatus::Idle => {
                ui.label(widgets::dim("Click Check for Updates to query GitHub Releases."));
            }
            UpdateStatus::Checking => {
                ui.horizontal(|ui| {
                    widgets::spinner(ui);
                    ui.label(widgets::dim("Checking GitHub Releases..."));
                });
            }
            UpdateStatus::UpToDate { channel_latest } => {
                let latest = channel_latest
                    .map(|v| format!(" (latest v{v})"))
                    .unwrap_or_default();
                widgets::status_dot_text(
                    ui,
                    ACCENT,
                    &format!("Up to date on {}{}", channel.label(), latest),
                    false,
                );
            }
            UpdateStatus::InstalledNewerThanChannel { channel_latest } => {
                widgets::notice(
                    ui,
                    WARN,
                    &format!(
                        "Installed v{} is newer than {} v{channel_latest} — switching to Stable will not downgrade. The next newer Stable release will be offered here.",
                        env!("CARGO_PKG_VERSION"),
                        channel.label()
                    ),
                );
            }
            UpdateStatus::Available(cand) => {
                let label = if cand.prerelease {
                    format!("Preview available: v{} ({} KiB)", cand.version, cand.asset_size / 1024)
                } else {
                    format!("Update available: v{} ({} KiB)", cand.version, cand.asset_size / 1024)
                };
                widgets::status_dot_text(ui, ACCENT, &label, false);
                if !cand.notes.trim().is_empty() {
                    ui.add_space(4.0);
                    let snippet: String = cand.notes.lines().take(6).collect::<Vec<_>>().join("\n");
                    ui.add(egui::Label::new(RichText::new(snippet).size(11.5).color(TEXT_DIM)).wrap());
                }
                ui.add_space(6.0);
                if let Some(why) = critical_why {
                    widgets::notice(
                        ui,
                        WARN,
                        &format!("Install & Restart disabled while {why}."),
                    );
                    let _ = widgets::btn_enabled(ui, false, Btn::Primary, "Install & Restart");
                } else if widgets::btn(ui, Btn::Primary, &format!("Install v{} & Restart", cand.version)).clicked() {
                    trigger_install = Some(cand);
                }
            }
            UpdateStatus::Downloading { candidate, downloaded, total } => {
                let frac = match total {
                    Some(t) if t > 0 => (downloaded as f32 / t as f32).clamp(0.0, 1.0),
                    _ => 0.0,
                };
                ui.label(widgets::dim(format!(
                    "Downloading & verifying v{} ({} / {} KiB)...",
                    candidate.version,
                    downloaded / 1024,
                    total.unwrap_or(candidate.asset_size) / 1024
                )));
                ui.add(egui::ProgressBar::new(frac).show_percentage());
            }
            UpdateStatus::InstallBlocked(cand, msg) => {
                widgets::notice(ui, WARN, &msg);
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if widgets::btn_enabled(ui, critical_why.is_none(), Btn::Secondary, "Retry Install & Restart").clicked() {
                        trigger_install = Some(cand);
                    }
                    if widgets::btn(ui, Btn::Ghost, "Open Releases").clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(&releases_url));
                    }
                });
            }
            UpdateStatus::ReadyToRestart(cand) => {
                widgets::status_dot_text(
                    ui,
                    ACCENT,
                    &format!("Applying v{} and restarting...", cand.version),
                    false,
                );
            }
            UpdateStatus::Failed(err) => {
                widgets::notice(ui, DANGER, &format!("Update error: {err}"));
            }
        }
    });

    if let Some(ch) = switch_chan {
        app.switch_update_channel(ch);
    }
    if new_launch_check != check_on_launch {
        app.updater.prefs.check_on_launch = new_launch_check;
        app.updater.prefs.save_default();
    }
    if trigger_check {
        app.check_for_updates();
    }
    if let Some(cand) = trigger_install {
        app.start_update_install(cand);
    }
}

fn bullet_card(ui: &mut Ui, title: &str, color: Color32, mark: &str, lines: &[&str]) {
    widgets::card(ui, |ui| {
        widgets::card_header(ui, title, "", |_| {});
        for line in lines {
            ui.horizontal_top(|ui| {
                ui.label(RichText::new(mark).font(font_semibold(13.0)).color(color));
                ui.add(egui::Label::new(RichText::new(*line).size(12.5).color(TEXT)).wrap());
            });
            ui.add_space(3.0);
        }
    });
}
