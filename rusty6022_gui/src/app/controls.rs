//! The panel of the controls, a section for each part of the device.

use eframe::egui::{self, RichText};
use rusty6022_lib::Scale;
use rusty6022_lib::protocol::{CAL_FREQUENCIES, fastest_rate};

use super::{App, ERROR_COLOR, Link, VERSION, grid, info, section, stepper};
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

const ACQUIRE_HINT: &str = "What a sample is made of at the time bases the device samples \
     faster for than they need: the slower ones, from 500 ns per division on. With Hi-res \
     and Peak detect the device samples as fast as it can at all of them, with Sample \
     slower at the slow ones: what is too fast for the device shows as something slower \
     whatever is made of its samples.\n\nSample takes the first of them alone: the noise and the spikes there are \
     show, and so does what is too fast, as something slower.\n\nHi-res makes it of all \
     of them with a filter: less noise, more than the eight bits of the ADC, and what is \
     too fast for the rate is kept out. The header of the screen tells how many bits it is \
     worth.\n\nPeak detect shows their mean, and behind it a band from the least to the \
     most of them: a spike too short for the time base still shows. Min, Max and Vpp are \
     of the band. The trigger is of the filtered signal, as with Hi-res.";

const FILTER_HINT: &str = "How well Hi-res keeps out what is too fast for the rate, and Peak \
     detect out of its trigger: the mean of the samples the device took, taken so many \
     times over. Each order holds what is too fast down by 13 dB more, and takes 4 dB more \
     off what is just below half the rate. At 2 MS/s and above the device takes too few \
     samples for it, and it is the plain mean.";

const FLAT_HINT: &str = "Hi-res gives back what its filter takes off below a quarter of the \
     rate: a sine reads its amplitude to within 0.1 dB there. Without it the filter of order \
     3 takes 0.4 dB off at a tenth of the rate, 1.7 dB at a fifth and 2.7 dB at a \
     quarter.\n\nWhat it costs: a third of a bit of noise, more of what is next to half the \
     rate, and an edge overshoots by up to 7 %.";

const ADC_HINT: &str = "The most the device samples at with Hi-res and Peak detect, 24 MS/s as it \
     comes: Max is as fast as it can, 30 MS/s with one channel and 15 MS/s with two. It \
     samples at the fastest rate no more than this that the rate of the time base is a whole \
     number of, and the header of the screen tells which.\n\nAt 30 MS/s the ADC is less \
     linear than below: of a sine, the second harmonic was 7 to 12 dB more on the device \
     tried, and the third and the fifth were there, which they were not at 24 and \
     16 MS/s.\n\nNothing filters before the ADC, and what the \
     signal has next to a multiple of the rate the device samples at shows as something \
     slow. A stream of bits has least of its noise next to the multiples of its own rate \
     and most between them: the sound in one of 4 Mbit/s has less noise at 24 or 16 MS/s \
     than at 30 MS/s.\n\nThe zero of the device at 30 MS/s is another than below, and so \
     is its calibration.";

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

const ZOOM_HINT: &str = "Shows a part of the screen larger, below it, at a faster time base. \
     What it shows is marked on the screen: drag it there, double click to centre it. Key Z.";

const ZOOM_NONE_HINT: &str = "No time base faster than that of the screen leaves the zoom \
     50 samples of it: it is not shown.";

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
                            "A trace computed from both channels, in volts. It is drawn \
                             around the centre of the screen.",
                        );
                    ui.end_row();
                });
            })
            .response
            .on_disabled_hover_text("The math trace is of both channels: enable them.");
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
                        ui.label("Amplitude")
                            .on_hover_text("From the lowest to the highest.");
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
                            "The harmonics 2 and 3, as much of each, that make a THD of so \
                             many percent.",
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
                            "Of the ADC, RMS, in its steps: about {ADC_NOISE} on the device."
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

    /// What the device can not tell of itself, and what the program and the
    /// device are, for a bug report.
    fn device_controls(&mut self, ui: &mut egui::Ui) {
        let zeros = self.zeros().map(zeros_told);
        let (zeroing, has_serial) = (self.zeroing, self.has_serial());
        let settings = &mut self.prefs.settings;
        let (mcp, remote) = (&mut self.prefs.mcp, &self.remote);
        let connected = match &self.link {
            Link::Connected(connected) => Some(connected),
            _ => None,
        };
        let (mut calibrate, mut forget) = (false, false);
        section(ui, "Device", None, true, |ui| {
            ui.label(format!("Rusty6022 {VERSION}"));
            if let Some(connected) = connected {
                ui.label(format!("{}, {}", connected.name, connected.details()));
            }
            ui.horizontal(|ui| {
                let hint = "The frequency of the square on the calibration output of the \
                     device, of about 2 V.";
                ui.label("Test signal").on_hover_text(hint);
                stepper(
                    ui,
                    "cal_frequency",
                    &mut settings.cal_frequency,
                    CAL_FREQUENCIES.into_iter(),
                    |hz| format_cal_frequency(*hz),
                );
            });
            if ui
                .button("Copy info")
                .on_hover_text(
                    "Copies the versions of the program and the firmware, the system and the \
                     device, for a bug report.",
                )
                .clicked()
            {
                ui.ctx().copy_text(info(connected));
            }
            ui.checkbox(&mut settings.ac_mod, "Modified for AC coupling")
                .on_hover_text(
                    "A device as it is sold is DC coupled only. One that has the capacitors \
                     and relays of the AC modification put in can be switched: this lets the \
                     coupling of the channels be chosen. On a device without them it does \
                     nothing.",
                );
            ui.horizontal(|ui| {
                let hint = "Finds what the device samples at 0 V, at each of its gains, below \
                     30 MS/s and at it, and has the levels from that: the device keeps the \
                     same in its EEPROM, as the factory wrote it, and that may be off by a \
                     tenth of a division or more, at 30 MS/s most of all.\n\nShort the \
                     inputs of the channels that are on first: the tip of the probe to its \
                     own ground clip. It takes a second. What is found is kept by the \
                     program for this device; nothing is written to the device.";
                let found = match &zeros {
                    Some(zeros) => format!("{hint}\n\nFound, in steps of the ADC:\n{zeros}"),
                    None if connected.is_some() && !has_serial => {
                        format!("{hint}\n\nThis device tells no serial number to keep them by.")
                    }
                    None => hint.to_owned(),
                };
                calibrate = ui
                    .add_enabled(has_serial && !zeroing, egui::Button::new("Calibrate zero"))
                    .on_hover_text(&found)
                    .on_disabled_hover_text(&found)
                    .clicked();
                if zeros.is_some() {
                    let hint = "Forgets the zeros that were found for this device: the levels \
                         are from those of its EEPROM again.";
                    forget = ui
                        .add_enabled(!zeroing, egui::Button::new("Forget"))
                        .on_hover_text(hint)
                        .on_disabled_hover_text(hint)
                        .clicked();
                }
            });
            // What the command line told is shown, and is not to change.
            let forced = remote.forced();
            let mut on = forced.unwrap_or(*mcp);
            ui.add_enabled_ui(forced.is_none(), |ui| {
                if ui
                    .checkbox(&mut on, "MCP server")
                    .on_hover_text(
                        "Lets other programs of this computer, an agent most of all, control \
                         this one: connect, set the controls, capture, and read the \
                         measurements, the samples and the screen. Any program of this \
                         computer can, without a password; none of another.",
                    )
                    .on_disabled_hover_text("Set with --mcp or --no-mcp for this run.")
                    .changed()
                {
                    *mcp = on;
                }
            });
            if let Some(url) = remote.url() {
                if ui
                    .link(&url)
                    .on_hover_text("What a client is given to connect. Click to copy.")
                    .clicked()
                {
                    ui.ctx().copy_text(url);
                }
            } else if let Some(error) = remote.error() {
                ui.colored_label(ERROR_COLOR, error);
            }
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
                            );
                        }
                    })
                    .response
                    .on_hover_text(ACQUIRE_HINT);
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
                            .on_disabled_hover_text("Of Hi-res alone.");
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
                "At this time base the samples are shown as they come, without a trigger.",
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
                "There is no math trace: it needs both channels and `Math` set.",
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
                        "What is chosen is not there: the trigger, and its level, are of \
                         {name} until it is."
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
                "Of what the trigger is of, as far as the screen reaches at its scale and \
                 position. Type it in, or drag the marker at the right of the screen.",
            );
            half = ui
                .add_enabled(can_half, egui::Button::new("50 %"))
                .on_hover_text(
                    "Halfway between the least and the most of the signal on the screen. T",
                )
                .clicked();
        });
        ui.end_row();
    });
    half
}
