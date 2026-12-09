//! The panel of the controls, a section for each part of the device.

use eframe::egui::{self, RichText};
use rusty6022_lib::Scale;
use rusty6022_lib::protocol::{CAL_FREQUENCIES, fastest_rate};

use super::{App, Link, grid, section, stepper};
use crate::analysis::MathOp;
use crate::format::{format_cal_frequency, format_math, format_scale, format_si, parse_volts};
use crate::generator::{ADC_NOISE, FREQUENCIES, Waveform, format_frequency, parse_frequency};
use crate::screen::{self, CHANNEL_COLORS, MATH_CHANNEL};
use crate::settings::{
    ADC_RATE, ADC_RATES, Acquisition, Coupling, H_DIVS, Label, NUM_CHANNELS, Probe, Settings,
    TimeScale, TriggerMode, TriggerSlope, UNITS_PER_DIV, V_DIVS,
};
use crate::state::View;
use rusty6022_lib::calibration::{GAINS, Zeros};
use rusty6022_lib::decimate::CIC_ORDERS;

const ACQUIRE_HINT: &str = "How each displayed point is made when the ADC samples faster than the time base needs (500 ns/div and slower).";

const FILTER_HINT: &str = "Order of the Hi-res CIC filter (also used for the Peak detect trigger). Each order adds 13 dB of alias rejection and about 4 dB of droop just below Nyquist.";

const FLAT_HINT: &str = "Compensate the Hi-res filter droop up to a quarter of the sample rate, so amplitudes read correctly. Costs about 1/3 bit of noise; edges overshoot by up to 7 %.";

const ADC_HINT: &str = "Maximum ADC rate for Hi-res and Peak detect (default 24 MS/s). The Max setting is 30 MS/s with one channel, where the ADC is less linear.";

/// What a sample is made of with each `Acquire`.
fn acquire_hint(acquisition: Acquisition) -> &'static str {
    match acquisition {
        Acquisition::Sample => {
            "Keep only the first ADC sample of each group. Noise and spikes stay visible; \
             fast signals may alias."
        }
        Acquisition::HiRes => {
            "Filter all ADC samples: less noise, more than 8 bits of resolution, and fast \
             signals rejected instead of aliased."
        }
        Acquisition::PeakDetect => {
            "Show the average with a min–max band behind it, so spikes shorter than one \
             displayed point still show. Min, Max and Vpp use the band."
        }
    }
}

/// The zeros that were found, a line for each channel and gain.
fn zeros_told(zeros: &Zeros) -> String {
    let mut lines = Vec::new();
    for channel in 0..NUM_CHANNELS {
        for (index, gain) in GAINS.into_iter().enumerate() {
            let [below, at] = [false, true].map(|fast| zeros.at(fast, index, channel));
            let line = match (below, at) {
                (None, None) => continue,
                (Some(below), None) => format!("{below}"),
                (None, Some(at)) => format!("{at} at 30 MS/s"),
                (Some(below), Some(at)) => format!("{below}, {at} at 30 MS/s"),
            };
            lines.push(format!("CH{} x{gain}: {line}", channel + 1));
        }
    }
    lines.join("\n")
}

const ZOOM_HINT: &str = "Show a magnified part of the screen below it, at a faster time base. \
     The zoomed region is marked on the screen: drag it, or double-click to centre it. Key: Z";

const ZOOM_NONE_HINT: &str = "Not available: at any faster time base the zoom would have fewer \
     than 50 samples.";

impl App {
    pub(super) fn controls(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            for idx in 0..NUM_CHANNELS {
                self.channel_controls(ui, idx);
            }
            self.math_controls(ui);
            self.horizontal_controls(ui);
            self.trigger_controls(ui);
            if self.virtual_connected() {
                self.signal_controls(ui);
            }
            self.device_controls(ui);
        });
    }

    /// The math trace, which is of both channels.
    fn math_controls(&mut self, ui: &mut egui::Ui) {
        let settings = &mut self.prefs.settings;
        // What it is set to is kept for when both are on.
        let both = settings.enabled_channels().len() == NUM_CHANNELS;
        section(ui, "Math", Some(screen::MATH_COLOR), true, |ui| {
            ui.add_enabled_ui(both, |ui| {
                grid(ui, "math", |ui| {
                    ui.label("Trace");
                    egui::ComboBox::from_id_salt("math")
                        .selected_text(settings.math.label())
                        .show_ui(ui, |ui| {
                            for op in MathOp::ALL {
                                ui.selectable_value(&mut settings.math, op, op.label());
                            }
                        })
                        .response
                        .on_hover_text(
                            "A trace computed from both channels, in volts, centred \
                             vertically on the screen.",
                        );
                    ui.end_row();
                });
            })
            .response
            .on_disabled_hover_text("Math needs both channels enabled.");
            if !both && settings.math != MathOp::Off {
                ui.weak("Not shown: it needs both channels.");
            }
        });
    }

    /// What the channels of the virtual device get.
    fn signal_controls(&mut self, ui: &mut egui::Ui) {
        let signals = &mut self.prefs.settings.signals;
        section(ui, "Signal", None, true, |ui| {
            for (idx, signal) in signals.iter_mut().enumerate() {
                ui.colored_label(CHANNEL_COLORS[idx], format!("Channel {}", idx + 1));
                grid(ui, ("signal", idx), |ui| {
                    ui.label("Waveform");
                    egui::ComboBox::from_id_salt(("waveform", idx))
                        .selected_text(signal.waveform.label())
                        .show_ui(ui, |ui| {
                            for waveform in Waveform::ALL {
                                ui.selectable_value(
                                    &mut signal.waveform,
                                    waveform,
                                    waveform.label(),
                                )
                                .on_hover_text(waveform.hint());
                            }
                        })
                        .response
                        .on_hover_text(signal.waveform.hint());
                    ui.end_row();
                    if signal.waveform.shaped() {
                        ui.label("Frequency");
                        let speed = signal.frequency * 0.005;
                        ui.add(
                            egui::DragValue::new(&mut signal.frequency)
                                .range(FREQUENCIES)
                                .speed(speed)
                                .custom_formatter(|hz, _| format_frequency(hz))
                                .custom_parser(parse_frequency),
                        );
                        ui.end_row();
                        ui.label("Amplitude").on_hover_text("Peak-to-peak.");
                        ui.add(
                            egui::DragValue::new(&mut signal.amplitude)
                                .range(0.0..=100.0)
                                .speed(0.01)
                                .suffix(" V"),
                        );
                        ui.end_row();
                        ui.label("Offset");
                        ui.add(
                            egui::DragValue::new(&mut signal.offset)
                                .range(-100.0..=100.0)
                                .speed(0.01)
                                .suffix(" V"),
                        );
                        ui.end_row();
                    }
                    if signal.waveform == Waveform::Sine {
                        ui.label("THD").on_hover_text(
                            "Adds equal 2nd and 3rd harmonics to give this total harmonic \
                             distortion.",
                        );
                        ui.add(
                            egui::DragValue::new(&mut signal.thd)
                                .range(0.0..=100.0)
                                .speed(0.01)
                                .suffix(" %"),
                        );
                        ui.end_row();
                    }
                    if signal.waveform != Waveform::Off {
                        ui.label("Noise").on_hover_text(format!(
                            "ADC noise, RMS, in LSB. The real device has about {ADC_NOISE}."
                        ));
                        ui.add(
                            egui::DragValue::new(&mut signal.noise)
                                .range(0.0..=50.0)
                                .speed(0.01)
                                .suffix(" steps"),
                        );
                        ui.end_row();
                    }
                });
            }
        });
    }

    /// What the device is, and what is set of it apart from a capture.
    fn device_controls(&mut self, ui: &mut egui::Ui) {
        let zeros = self.zeros().map(zeros_told);
        let (zeroing, has_serial) = (self.zeroing, self.has_serial());
        let settings = &mut self.prefs.settings;
        let connected = match &self.link {
            Link::Connected(connected) => Some(connected),
            _ => None,
        };
        let (mut calibrate, mut forget) = (false, false);
        section(ui, "Device", None, true, |ui| {
            if let Some(connected) = connected {
                ui.label(format!("{}, {}", connected.name, connected.details()));
            }
            ui.horizontal(|ui| {
                let hint = "Frequency of the ~2 V square wave on the calibration output.";
                ui.label("Test signal").on_hover_text(hint);
                stepper(
                    ui,
                    "cal_frequency",
                    &mut settings.cal_frequency,
                    CAL_FREQUENCIES.into_iter(),
                    |hz| format_cal_frequency(*hz),
                );
            });
            ui.horizontal(|ui| {
                let hint = "Measure the 0 V offset of each gain and use it instead of the factory \
                     calibration in the EEPROM, which may be off. Short the inputs of the \
                     enabled channels first (probe tip to its ground clip). Nothing is \
                     written to the device.";
                let found = match &zeros {
                    Some(zeros) => {
                        format!("{hint}\n\nMeasured zero levels, in ADC codes (LSB):\n{zeros}")
                    }
                    None if connected.is_some() && !has_serial => {
                        format!(
                            "{hint}\n\nNot available: this device reports no serial number to \
                             store the result under."
                        )
                    }
                    None => hint.to_owned(),
                };
                calibrate = ui
                    .add_enabled(has_serial && !zeroing, egui::Button::new("Calibrate zero"))
                    .on_hover_text(&found)
                    .on_disabled_hover_text(&found)
                    .clicked();
                if zeros.is_some() {
                    let hint = "Discard the measured offsets for this device and go back to the \
                         factory calibration in its EEPROM.";
                    forget = ui
                        .add_enabled(!zeroing, egui::Button::new("Forget"))
                        .on_hover_text(hint)
                        .on_disabled_hover_text(hint)
                        .clicked();
                }
            });
        });
        if calibrate {
            self.calibrate_zero();
        }
        if forget {
            self.forget_zero();
        }
    }

    fn channel_controls(&mut self, ui: &mut egui::Ui, idx: usize) {
        let color = CHANNEL_COLORS[idx];
        let ac_mod = self.prefs.settings.ac_mod;
        let channel = &mut self.prefs.settings.channels[idx];
        // The scale is told with the probe in it.
        let probe = channel.probe;
        section(
            ui,
            &format!("Channel {}", idx + 1),
            Some(color),
            true,
            |ui| {
                ui.checkbox(&mut channel.enabled, "Enabled");
                // One that is off leaves its room to the rest.
                if !channel.enabled {
                    return;
                }
                ui.scope(|ui| {
                    grid(ui, ("channel", idx), |ui| {
                        ui.label("Scale");
                        stepper(
                            ui,
                            ("scale", idx),
                            &mut channel.scale,
                            Scale::ALL.into_iter(),
                            |v| format!("{}/div", format_scale(*v, probe)),
                        );
                        ui.end_row();

                        ui.label("Position");
                        ui.add(
                            egui::Slider::new(
                                &mut channel.offset_div,
                                -V_DIVS / 2.0..=V_DIVS / 2.0,
                            )
                            .step_by(1.0 / UNITS_PER_DIV as f64)
                            .fixed_decimals(2)
                            .suffix(" div"),
                        );
                        ui.end_row();

                        if ac_mod {
                            ui.label("Coupling");
                            ui.horizontal(|ui| {
                                for option in Coupling::ALL {
                                    ui.selectable_value(
                                        &mut channel.coupling,
                                        option,
                                        option.label(),
                                    );
                                }
                            });
                            ui.end_row();
                        }

                        ui.label("Probe");
                        ui.horizontal(|ui| {
                            for option in Probe::ALL {
                                ui.selectable_value(&mut channel.probe, option, option.label());
                            }
                        });
                        ui.end_row();
                    });
                });
            },
        );
    }

    fn horizontal_controls(&mut self, ui: &mut egui::Ui) {
        let settings = &mut self.prefs.settings;
        let (zoom_on, zoom) = (&mut self.prefs.zoom_on, &mut self.prefs.zoom);
        let view = &mut self.prefs.view;
        section(ui, "Horizontal", None, true, |ui| {
            grid(ui, "horizontal", |ui| {
                ui.label("Time base");
                stepper(
                    ui,
                    "time_scale",
                    &mut settings.time_scale,
                    TimeScale::all(),
                    |v| format!("{}/div", v.label()),
                );
                ui.end_row();

                ui.label("Position");
                ui.add(
                    egui::Slider::new(&mut settings.time_offset_div, -H_DIVS / 2.0..=H_DIVS / 2.0)
                        .step_by(1.0 / UNITS_PER_DIV as f64)
                        .fixed_decimals(2)
                        .suffix(" div"),
                );
                ui.end_row();

                ui.label("Zoom").on_hover_text(ZOOM_HINT);
                let faster = settings.zoom_scales();
                ui.horizontal(|ui| {
                    // The box stays to be ticked where the zoom has no
                    // time base: it is shown again once it has one.
                    if ui.checkbox(zoom_on, "").on_hover_text(ZOOM_HINT).changed() && *zoom_on {
                        *view = View::Time;
                    }
                    let none = faster.is_empty();
                    ui.add_enabled_ui(*zoom_on && !none, |ui| {
                        stepper(
                            ui,
                            "zoom_scale",
                            &mut zoom.time_scale,
                            faster.into_iter(),
                            |v| format!("{}/div", v.label()),
                        );
                    })
                    .response
                    .on_disabled_hover_text(if none {
                        ZOOM_NONE_HINT
                    } else {
                        ZOOM_HINT
                    });
                });
                ui.end_row();

                ui.label("Acquire").on_hover_text(ACQUIRE_HINT);
                egui::ComboBox::from_id_salt("acquisition")
                    .selected_text(settings.acquisition.label())
                    .show_ui(ui, |ui| {
                        for acquisition in Acquisition::ALL {
                            ui.selectable_value(
                                &mut settings.acquisition,
                                acquisition,
                                acquisition.label(),
                            )
                            .on_hover_text(acquire_hint(acquisition));
                        }
                    })
                    .response
                    .on_hover_text(format!(
                        "{ACQUIRE_HINT}\n\n{}: {}",
                        settings.acquisition.label(),
                        acquire_hint(settings.acquisition)
                    ));
                ui.end_row();

                ui.label("Filter").on_hover_text(FILTER_HINT);
                ui.horizontal(|ui| {
                    ui.add_enabled_ui(settings.acquisition != Acquisition::Sample, |ui| {
                        egui::ComboBox::from_id_salt("hi_res_order")
                            .selected_text(format!("Order {}", settings.hi_res_order))
                            .show_ui(ui, |ui| {
                                for order in CIC_ORDERS {
                                    ui.selectable_value(
                                        &mut settings.hi_res_order,
                                        order,
                                        format!("Order {order}"),
                                    );
                                }
                            })
                            .response
                            .on_hover_text(FILTER_HINT);
                    });
                    ui.add_enabled_ui(settings.acquisition == Acquisition::HiRes, |ui| {
                        ui.checkbox(&mut settings.hi_res_flat, "Flat")
                            .on_hover_text(FLAT_HINT)
                            .on_disabled_hover_text("Only for Hi-res.");
                    });
                });
                ui.end_row();

                ui.label("ADC").on_hover_text(ADC_HINT);
                ui.add_enabled_ui(settings.acquisition != Acquisition::Sample, |ui| {
                    let channels = settings.sampled_channels();
                    let label = |rate: Option<u32>| match rate {
                        Some(rate) => format_si(rate as f64, "Sa/s"),
                        // Of the ADC at 30 MS/s alone, which two channels
                        // never have.
                        None if fastest_rate(channels) > ADC_RATE => format!(
                            "Max ({}, less linear)",
                            format_si(fastest_rate(channels) as f64, "Sa/s")
                        ),
                        None => {
                            format!("Max ({})", format_si(fastest_rate(channels) as f64, "Sa/s"))
                        }
                    };
                    egui::ComboBox::from_id_salt("adc_rate")
                        .selected_text(label(settings.adc_rate))
                        .show_ui(ui, |ui| {
                            for rate in std::iter::once(None).chain(ADC_RATES.map(Some)) {
                                ui.selectable_value(&mut settings.adc_rate, rate, label(rate));
                            }
                        })
                        .response
                        .on_hover_text(ADC_HINT);
                });
                ui.end_row();
            });
        });
    }

    fn trigger_controls(&mut self, ui: &mut egui::Ui) {
        let can_half = self.can_trigger_at_half();
        let settings = &mut self.prefs.settings;
        // Samples that are shown as they come have none.
        let rolls = settings.roll();
        let mut half = false;
        section(ui, "Trigger", None, true, |ui| {
            ui.add_enabled_ui(!rolls, |ui| {
                half = trigger_grid(ui, settings, can_half);
            })
            .response
            .on_disabled_hover_text(
                "No trigger in roll mode: at this time base samples scroll in as they arrive.",
            );
        });
        if half {
            self.trigger_at_half();
        }
    }
}

/// The controls of the trigger. Whether the level is to be put at half of
/// the signal, which takes the traces.
fn trigger_grid(ui: &mut egui::Ui, settings: &mut Settings, can_half: bool) -> bool {
    let mut half = false;
    // The level is a place on the screen, in the steps of it, and told in
    // volts of what the trigger is of, or in the unit of the math trace.
    let (zero, per_div) = settings.trigger_scale();
    let unit = settings.trigger_unit();
    grid(ui, "trigger", |ui| {
        ui.label("Source");
        ui.horizontal(|ui| {
            for ch in 1..=NUM_CHANNELS {
                let text = RichText::new(format!("CH{}", ch)).color(CHANNEL_COLORS[ch - 1]);
                ui.selectable_value(&mut settings.trigger_source, ch, text);
            }
            let text = RichText::new("Math").color(screen::MATH_COLOR);
            ui.add_enabled_ui(settings.math_shown(), |ui| {
                ui.selectable_value(&mut settings.trigger_source, MATH_CHANNEL, text);
            })
            .response
            .on_disabled_hover_text(
                "No math trace: enable both channels and choose one under Math.",
            );
            // The source chosen is kept for when it is there again; until
            // then the trigger, and the level, are of another.
            let used = settings.trigger_channel();
            if used != settings.trigger_source {
                let (name, color) = match used {
                    MATH_CHANNEL => ("Math".to_owned(), screen::MATH_COLOR),
                    ch => (format!("CH{ch}"), CHANNEL_COLORS[ch - 1]),
                };
                ui.label(RichText::new(format!("→ {name}")).color(color))
                    .on_hover_text(format!(
                        "The selected source is not available, so the trigger and its \
                         level use {name} until it is."
                    ));
            }
        });
        ui.end_row();

        ui.label("Mode");
        ui.horizontal(|ui| {
            for option in TriggerMode::ALL {
                ui.selectable_value(&mut settings.trigger_mode, option, option.label());
            }
        });
        ui.end_row();

        ui.label("Slope");
        ui.horizontal(|ui| {
            for option in TriggerSlope::ALL {
                ui.selectable_value(&mut settings.trigger_slope, option, option.label());
            }
        });
        ui.end_row();

        ui.label("Level");
        ui.horizontal(|ui| {
            ui.spacing_mut().slider_width = 70.0;
            ui.add(
                egui::Slider::new(
                    &mut settings.trigger_level_div,
                    -V_DIVS / 2.0..=V_DIVS / 2.0,
                )
                .step_by(1.0 / UNITS_PER_DIV as f64)
                .custom_formatter(|div, _| format_math((div as f32 - zero) * per_div, unit))
                .custom_parser(|text| {
                    parse_volts(text).map(|volts| zero as f64 + volts / per_div as f64)
                }),
            )
            .on_hover_text(
                "Trigger level, within the visible range of the source. Type a value \
                 (e.g. 0.5, 500 mV) or drag the marker at the right edge of the screen.",
            );
            half = ui
                .add_enabled(can_half, egui::Button::new("50 %"))
                .on_hover_text(
                    "Set the level halfway between the minimum and maximum of the signal \
                     on screen. Key: T",
                )
                .clicked();
        });
        ui.end_row();
    });
    half
}
