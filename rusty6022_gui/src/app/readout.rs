//! The measurements: made of each capture, and their table under the
//! screen.

use std::time::Instant;

use eframe::egui::{self, Color32};

use super::{App, ERROR_COLOR, db_unit_hint};
use crate::analysis::{self, Math};
use crate::format::{format_distortion, format_math, format_si, format_volts};
use crate::measure::{self, DbUnit, Measure, ThdNLimit};
use crate::screen::{self, CHANNEL_COLORS, MATH_CHANNEL, Trace};
use crate::settings::{NUM_CHANNELS, Settings};

/// As wide as what `format_volts` makes gets, with a sign and without one,
/// and what `format_math` makes of volts squared.
const WIDEST_VOLTS: &str = "-888 mV";

const WIDEST_VOLTS_POSITIVE: &str = "888 mV";

/// Of `Vpp` of a channel that clips.
const WIDEST_CLIPPED: &str = "> 888 mV";

/// Told at the name of a row whose channel clips.
const CLIPPED_HINT: &str = "The signal is beyond what the input takes at this scale, and what \
     is measured is of what is left of it: Vpp is that much at least, and the levels, the \
     edges and the distortion are not those of the signal. A larger scale takes more.";

/// Whether a measurement is of the levels of the signal, which one that
/// clips has not: the times from one pass of the middle to the next hold.
fn of_levels(measure: Measure) -> bool {
    !matches!(
        measure,
        Measure::Freq | Measure::Period | Measure::Duty | Measure::HighWidth | Measure::LowWidth
    )
}

const WIDEST_MATH: &str = "-88.8888 V²";

/// The same of `format_si` in hertz and in seconds, and of an edge that is
/// too fast to measure.
const WIDEST_HZ: &str = "888.888 kHz";

const WIDEST_SECS: &str = "888.888 ms";

const WIDEST_EDGE: &str = "< 888.888 ns";

/// What the measurements are of, whatever the capture.
#[derive(Clone, PartialEq)]
pub(super) struct ReadoutOf {
    settings: Settings,
    limit: ThdNLimit,
}

/// What is measured of a trace, by its place in a row of
/// `App::measurements`.
#[derive(Clone, Copy)]
enum Value {
    Pp,
    Mean,
    Min,
    Max,
    Rms,
    Period,
    Duty,
    AcRms,
    Rise,
    Fall,
    Thd,
    ThdN,
    /// Of THD: how many harmonics it leaves out.
    LeftOut,
    /// By how many dB the samples have less of the fundamental than the
    /// signal, and whether that is beyond the part of the rate they are
    /// flat in, as one or zero.
    Droop,
    BeyondFlat,
    /// Of THD+N: the band it is of, from and to, in Hz.
    BandLow,
    BandHigh,
}

impl Value {
    const COUNT: usize = Self::BandHigh as usize + 1;

    /// A row of these; what is not among them there is none of.
    fn row(values: impl IntoIterator<Item = (Self, Option<f64>)>) -> Vec<Option<f64>> {
        let mut row = vec![None; Self::COUNT];
        for (value, measured) in values {
            row[value as usize] = measured;
        }
        row
    }

    /// This one of a row, if it has it.
    fn of(self, row: &[Option<f64>]) -> Option<f64> {
        row.get(self as usize).copied().flatten()
    }
}

/// The value of a row that a measurement of the math trace shows: it has
/// its levels only.
fn math_value(measure: Measure) -> Option<Value> {
    match measure {
        Measure::Vpp => Some(Value::Pp),
        Measure::Mean => Some(Value::Mean),
        Measure::Min => Some(Value::Min),
        Measure::Max => Some(Value::Max),
        _ => None,
    }
}

/// Every measurement of a row by the name it is remembered by, as a
/// number: volts, seconds, hertz, ratios, and the level in dBV. Of the
/// math trace, with `math`, those it has.
pub(super) fn named_values(values: &[Option<f64>], math: bool) -> Vec<(&'static str, Option<f64>)> {
    let period = Value::Period.of(values);
    let duty = Value::Duty.of(values);
    Measure::ALL
        .into_iter()
        .filter(|measure| !math || math_value(*measure).is_some())
        .map(|measure| {
            let value = match measure {
                Measure::Vpp => Value::Pp.of(values),
                Measure::Mean => Value::Mean.of(values),
                Measure::Min => Value::Min.of(values),
                Measure::Max => Value::Max.of(values),
                Measure::Rms => Value::Rms.of(values),
                Measure::AcRms => Value::AcRms.of(values),
                Measure::Level => Value::AcRms
                    .of(values)
                    .and_then(|volts| DbUnit::Dbv.level(volts)),
                Measure::Freq => period.map(|period| 1.0 / period),
                Measure::Period => period,
                Measure::Duty => duty,
                Measure::HighWidth => period.zip(duty).map(|(period, duty)| period * duty),
                Measure::LowWidth => period.zip(duty).map(|(period, duty)| period * (1.0 - duty)),
                Measure::Rise => Value::Rise.of(values),
                Measure::Fall => Value::Fall.of(values),
                Measure::Thd => Value::Thd.of(values),
                Measure::ThdN => Value::ThdN.of(values),
            };
            (measure.name(), value)
        })
        .collect()
}

/// What a row tells of the fundamental and the samples: by how many dB they
/// have less of it than the signal, and whether that is beyond the part of
/// the rate they are flat in; and how many harmonics THD leaves out. Of the
/// mean of the captures shown, as the rest.
pub(super) fn flat_values(values: &[Option<f64>]) -> (Option<f64>, Option<bool>, Option<usize>) {
    (
        Value::Droop.of(values),
        Value::BeyondFlat.of(values).map(|beyond| beyond >= 0.5),
        Value::LeftOut.of(values).map(|left| left.round() as usize),
    )
}

/// What the hover of THD tells: what it is of.
fn thd_told(values: &[Option<f64>]) -> String {
    let mut told = format!(
        "Of the harmonics 2 to {}, each set right by what the filter of Hi-res \
         or the mean takes off of it.",
        analysis::HARMONICS_LAST
    );
    if let (_, _, Some(left @ 1..)) = flat_values(values) {
        told += &format!(
            " {left} of them are not counted: at half the rate or above, or held \
             down too much to set right. A faster time base has them."
        );
    }
    told
}

/// The band THD+N of a row is of, from and to, in Hz.
pub(super) fn thd_n_band(values: &[Option<f64>]) -> Option<(f64, f64)> {
    Value::BandLow.of(values).zip(Value::BandHigh.of(values))
}

/// What the hover of THD+N tells: the band it is of.
fn thd_n_told(values: &[Option<f64>], half_rate: f64) -> Option<String> {
    let (low, high) = thd_n_band(values)?;
    // Half the rate unless the limit of the menu ends it before.
    let (ends, lower) = if high >= half_rate * 0.999 {
        (
            ", half the sample rate",
            " A slower time base ends it lower, and so does a limit under Measure.",
        )
    } else {
        (
            ", the limit under Measure",
            " Harmonics above it are in THD and not in this, which may so be the less \
             of the two.",
        )
    };
    Some(format!(
        "Of all from {} to {}{ends}: the noise there is more of the wider the band. \
         Two of them compare only over the same band; audio analyzers have 20 Hz to \
         20 kHz.{lower}",
        format_si(low, "Hz"),
        format_si(high, "Hz"),
    ))
}

/// In place of a measurement there is none of.
const NO_VALUE: &str = "—";

/// What the table of the measurements is: see `App::readout_table`.
pub(super) struct ReadoutTable {
    rows: Vec<usize>,
    label: f32,
    columns: Vec<f32>,
    blocks: Vec<std::ops::Range<usize>>,
}

/// Room between the columns of the measurements.
const READOUT_GAP: f32 = 12.0;

/// As wide as the text of a measurement of a channel gets.
fn widest(measure: Measure) -> &'static str {
    match measure {
        Measure::Vpp => WIDEST_CLIPPED,
        Measure::Rms | Measure::AcRms => WIDEST_VOLTS_POSITIVE,
        Measure::Mean | Measure::Min | Measure::Max => WIDEST_VOLTS,
        Measure::Level => "-88.8 dBV",
        Measure::Freq => WIDEST_HZ,
        Measure::Period | Measure::HighWidth | Measure::LowWidth => WIDEST_SECS,
        Measure::Duty => "100.0 %",
        Measure::Rise | Measure::Fall => WIDEST_EDGE,
        Measure::Thd | Measure::ThdN => "88.88 % (-88.8 dB)",
    }
}

/// What THD and THD+N need to be measured.
const DISTORTION_NEEDS: &str = "Needs at least six whole periods of the signal on the screen.";

/// Why there is a THD and no THD+N.
const ABOVE_LIMIT: &str = "The fundamental is above `THD+N up to` under Measure: what is \
                           below it is no part of a sine that is not there.";

impl App {
    /// Adds the measurements of a capture that is new, or of the last one
    /// at settings that are, to what is shown.
    pub(super) fn measure(&mut self, ctx: &egui::Context, math: Option<&Math>) {
        let of = (
            self.captures,
            ReadoutOf {
                settings: self.prefs.settings.clone(),
                limit: self.prefs.thd_n_limit,
            },
        );
        if self.readout_of.as_ref() != Some(&of) {
            if self
                .readout_of
                .as_ref()
                .is_none_or(|(_, readout_of)| *readout_of != of.1)
            {
                self.readout.clear();
            }
            // Of a dozen passes over the samples: only when it is shown.
            let distortion = self
                .prefs
                .measures
                .iter()
                .any(|measure| matches!(measure, Measure::Thd | Measure::ThdN));
            self.readout.add(self.measurements(math, distortion));
            self.readout_of = Some(of);
        }
        // Drawn again when it is due, whether captures come or not.
        if let Some(due) = self.readout.update(Instant::now()) {
            ctx.request_repaint_after(due);
        }
    }

    /// Simple measurements of what is on screen: a row for each trace, in
    /// volts and seconds, each where [`Value`] has it. THD and THD+N only
    /// with `distortion`.
    pub(super) fn measurements(&self, math: Option<&Math>, distortion: bool) -> Vec<measure::Row> {
        // Of a trace with zero at `zero` divisions and `per_div` to the
        // division.
        let min_max_mean = |trace: &Trace, zero: f32, per_div: f32| {
            let (min, max, mean) = trace.min_max_mean()?;
            let level = |div: f32| Some(((div - zero) * per_div) as f64);
            Some([
                (Value::Pp, Some(((max - min) * per_div) as f64)),
                (Value::Mean, level(mean)),
                (Value::Min, level(min)),
                (Value::Max, level(max)),
            ])
        };
        let mut rows = Vec::new();
        if let Some(math) = math
            && let Some(levels) = min_max_mean(&math.trace, 0.0, math.per_div)
        {
            rows.push((MATH_CHANNEL, Value::row(levels)));
        }
        for trace in &self.traces {
            let secs_per_sample = self.prefs.settings.time_scale.secs() / trace.per_div as f64;
            let channel = &self.prefs.settings.channels[trace.channel - 1];
            let volts_per_div = channel.volts_per_div();
            let volts = |div: f32| (div - channel.offset_div) * volts_per_div;
            let Some(levels) = min_max_mean(trace, channel.offset_div, volts_per_div) else {
                continue;
            };
            let cycles = measure::cycles(&trace.divs);
            let rms = measure::rms(&trace.divs, cycles.as_ref(), volts);
            let ac_rms = measure::ac_rms(&trace.divs, cycles.as_ref(), volts);
            // Of the curve where it is drawn: an edge of few samples is
            // more of it than of them.
            let edges = if self.prefs.smooth && !trace.curve.is_empty() {
                let step = trace.curve_step as f32;
                let edges = measure::edges(&trace.curve);
                measure::Edges {
                    rise: edges.rise.map(|rise| rise / step),
                    fall: edges.fall.map(|fall| fall / step),
                }
            } else {
                measure::edges(&trace.divs)
            };
            let secs = |samples: f32| samples as f64 * secs_per_sample;
            let config = self.frame.as_ref().map(|frame| &frame.config);
            let distortion = cycles.as_ref().filter(|_| distortion).and_then(|cycles| {
                // Of turns to the sample, in Hz, and of Hz in them.
                let limit = self.prefs.thd_n_limit.hz();
                analysis::distortion_within(
                    &trace.divs,
                    cycles.period as f64,
                    |frequency| {
                        config.map_or(1.0, |config| config.response(frequency / secs_per_sample))
                    },
                    limit.map(|hz| hz as f64 * secs_per_sample),
                )
            });
            let period = cycles.as_ref().map(|cycles| secs(cycles.period));
            let hz = period.map(|period| 1.0 / period);
            let droop = config.zip(hz).map(|(config, hz)| config.droop_db(hz));
            let beyond = config
                .zip(hz)
                .map(|(config, hz)| config.beyond_flat(hz) as u8 as f64);
            let duty = cycles.as_ref().map(|cycles| cycles.duty as f64);
            let of_band = distortion.filter(|distortion| distortion.thd_n.is_some());
            let values = Value::row(levels.into_iter().chain([
                (Value::Rms, rms.map(f64::from)),
                (Value::Period, period),
                (Value::Duty, duty),
                (Value::AcRms, ac_rms.map(f64::from)),
                (Value::Rise, edges.rise.map(secs)),
                (Value::Fall, edges.fall.map(secs)),
                (Value::Thd, distortion.map(|distortion| distortion.thd)),
                (
                    Value::ThdN,
                    distortion.and_then(|distortion| distortion.thd_n),
                ),
                (
                    Value::LeftOut,
                    distortion.map(|distortion| distortion.left_out as f64),
                ),
                (Value::Droop, droop),
                (Value::BeyondFlat, beyond),
                // Of parts of the rate, in Hz: where there is a THD+N.
                (
                    Value::BandLow,
                    of_band.map(|distortion| distortion.band.0 / secs_per_sample),
                ),
                (
                    Value::BandHigh,
                    of_band.map(|distortion| distortion.band.1 / secs_per_sample),
                ),
            ]));
            rows.push((trace.channel, values));
        }
        rows
    }

    /// What the table of the measurements is: the rows, of the channels
    /// and the math trace, and the widths of its columns, the first that of
    /// the names of the rows; and the columns in each block, as many as fit
    /// `width` side by side. A block that does not fit goes below the one
    /// before. All of it as wide as the values get, not as they are: the
    /// table is not to change with each capture.
    pub(super) fn readout_table(
        &self,
        ui: &egui::Ui,
        math: Option<&Math>,
        width: f32,
    ) -> ReadoutTable {
        let font = egui::TextStyle::Body.resolve(ui.style());
        let width_of = |text: &str| {
            ui.painter()
                .layout_no_wrap(text.to_owned(), font.clone(), Color32::WHITE)
                .size()
                .x
        };
        let mut rows: Vec<usize> = self.traces.iter().map(|trace| trace.channel).collect();
        if math.is_some() {
            rows.push(MATH_CHANNEL);
        }
        let label = ["CH1", "CH2", "M"]
            .into_iter()
            .map(width_of)
            .fold(0.0, f32::max);
        let math_widest = math.map(|math| {
            if math.unit == "V" {
                WIDEST_VOLTS
            } else {
                WIDEST_MATH
            }
        });
        let columns: Vec<f32> = self
            .prefs
            .measures
            .iter()
            .map(|&measure| {
                let mut widest = width_of(measure.label()).max(width_of(widest(measure)));
                if let Some(math_widest) = math_widest.filter(|_| math_value(measure).is_some()) {
                    widest = widest.max(width_of(math_widest));
                }
                widest + READOUT_GAP
            })
            .collect();
        let spacing = ui.spacing().item_spacing.x;
        let mut blocks: Vec<std::ops::Range<usize>> = Vec::new();
        let mut used = label + spacing;
        for (idx, column) in columns.iter().enumerate() {
            match blocks.last_mut() {
                Some(block) if used + column + spacing <= width => block.end = idx + 1,
                _ => {
                    blocks.push(idx..idx + 1);
                    used = label + spacing;
                }
            }
            used += column + spacing;
        }
        ReadoutTable {
            rows,
            label,
            columns,
            blocks,
        }
    }

    /// How many lines the measurements take.
    pub(super) fn readout_lines(&self, table: &ReadoutTable) -> usize {
        if !self.prefs.measures_on {
            return 0;
        }
        if self.traces.is_empty() || table.blocks.is_empty() {
            return 1;
        }
        table
            .blocks
            .iter()
            .map(|block| 1 + self.block_rows(table, block).count())
            .sum()
    }

    /// The rows of a block of the table: not that of the math trace if it
    /// has none of the measurements there.
    fn block_rows<'a>(
        &self,
        table: &'a ReadoutTable,
        block: &std::ops::Range<usize>,
    ) -> impl Iterator<Item = usize> + 'a {
        let math = self.prefs.measures[block.clone()]
            .iter()
            .any(|measure| math_value(*measure).is_some());
        table
            .rows
            .iter()
            .copied()
            .filter(move |row| *row != MATH_CHANNEL || math)
    }

    /// The measurements as `measure` has them shown: a table with a column
    /// for each, a row for each trace.
    pub(super) fn readout(&self, ui: &mut egui::Ui, math: Option<&Math>, table: &ReadoutTable) {
        if !self.prefs.measures_on {
            return;
        }
        if self.traces.is_empty() {
            ui.weak("No data captured yet.");
            return;
        }
        if table.blocks.is_empty() {
            ui.weak("Nothing to measure is chosen: see Measure.");
            return;
        }
        let font = egui::TextStyle::Body.resolve(ui.style());
        let height = ui.spacing().interact_size.y;
        let text_color = ui.visuals().text_color();
        let weak = ui.visuals().weak_text_color();
        // A cell, the text at its right: a value that gets longer or
        // shorter from one capture to the next, a sign coming and going,
        // is not to move its last digits.
        let cell = |ui: &mut egui::Ui, width: f32, text: &str, color: Color32| {
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
            ui.painter().text(
                rect.right_center(),
                egui::Align2::RIGHT_CENTER,
                text,
                font.clone(),
                color,
            );
            response
        };
        let label = |ui: &mut egui::Ui, text: &str, color: Color32| {
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(table.label, height), egui::Sense::hover());
            ui.painter().text(
                rect.left_center(),
                egui::Align2::LEFT_CENTER,
                text,
                font.clone(),
                color,
            );
            response
        };
        // As the header of the screen has it: for some captures after one
        // that clipped, so that it can be read.
        let clips = |row: usize| {
            let clips = |idx: usize| {
                self.clipped_lately[idx] > 0 && self.prefs.settings.channels[idx].enabled
            };
            match row {
                MATH_CHANNEL => (0..NUM_CHANNELS).any(clips),
                channel => clips(channel - 1),
            }
        };
        for block in &table.blocks {
            ui.horizontal(|ui| {
                label(ui, "", weak);
                for idx in block.clone() {
                    let measure = self.prefs.measures[idx];
                    cell(ui, table.columns[idx], measure.label(), weak)
                        .on_hover_text(measure.hint());
                }
            });
            for row in self.block_rows(table, block) {
                let Some(values) = self.readout.row(row) else {
                    // Its place is kept: the table is not to jump.
                    ui.allocate_space(egui::vec2(0.0, height));
                    continue;
                };
                let clipped = clips(row);
                let color_of = |measure: Measure| {
                    if clipped && of_levels(measure) {
                        ERROR_COLOR
                    } else {
                        text_color
                    }
                };
                ui.horizontal(|ui| {
                    let name = if row == MATH_CHANNEL {
                        label(ui, "M", screen::MATH_COLOR)
                            .on_hover_text(self.prefs.settings.math.label())
                    } else {
                        label(ui, &format!("CH{row}"), CHANNEL_COLORS[row - 1])
                    };
                    if clipped {
                        name.on_hover_text(CLIPPED_HINT);
                    }
                    let secs_per_sample = self.trace_of(row).map_or(1.0, |trace| {
                        self.prefs.settings.time_scale.secs() / trace.per_div as f64
                    });
                    for idx in block.clone() {
                        let measure = self.prefs.measures[idx];
                        let width = table.columns[idx];
                        if row == MATH_CHANNEL {
                            // Of the math trace, only its levels.
                            let value = math_value(measure).map(|value| {
                                value.of(values).map_or(NO_VALUE.to_owned(), |v| {
                                    format_math(v as f32, math.map_or("V", |math| math.unit))
                                })
                            });
                            let value = value.as_deref().unwrap_or("");
                            cell(ui, width, value, color_of(measure));
                            continue;
                        }
                        let value = self
                            .measured(measure, values, secs_per_sample)
                            .map(|value| match measure {
                                Measure::Vpp if clipped => format!("> {value}"),
                                _ => value,
                            });
                        let needs = match measure {
                            Measure::Freq
                            | Measure::Period
                            | Measure::Duty
                            | Measure::HighWidth
                            | Measure::LowWidth => Value::Period.of(values).is_none().then_some(
                                "Needs at least one whole period of the signal on the screen.",
                            ),
                            Measure::Rise => Value::Rise
                                .of(values)
                                .is_none()
                                .then_some("Needs a rising edge on the screen, from base to top."),
                            Measure::Fall => Value::Fall
                                .of(values)
                                .is_none()
                                .then_some("Needs a falling edge on the screen, from top to base."),
                            Measure::Thd | Measure::ThdN if Value::Thd.of(values).is_none() => {
                                Some(DISTORTION_NEEDS)
                            }
                            Measure::ThdN => {
                                Value::ThdN.of(values).is_none().then_some(ABOVE_LIMIT)
                            }
                            _ => None,
                        };
                        let value = value.as_deref().unwrap_or(NO_VALUE);
                        let response = cell(ui, width, value, color_of(measure));
                        if let Some(needs) = needs {
                            response.on_hover_text(needs);
                        } else if matches!(measure, Measure::Thd) {
                            response.on_hover_text(thd_told(values));
                        } else if matches!(measure, Measure::ThdN)
                            && let Some(told) = thd_n_told(values, 0.5 / secs_per_sample)
                        {
                            response.on_hover_text(told);
                        }
                    }
                });
            }
        }
    }

    /// The text of a measurement of a row, if it has a value.
    fn measured(
        &self,
        measure: Measure,
        values: &[Option<f64>],
        secs_per_sample: f64,
    ) -> Option<String> {
        let volts = |value: Value| value.of(values).map(|v| format_volts(v as f32));
        let period = Value::Period.of(values);
        let duty = Value::Duty.of(values);
        // What took less than two samples was not measured: the samples
        // are too far apart to tell.
        let edge = |value: Value| {
            let least = 2.0 * secs_per_sample;
            value.of(values).map(|secs| {
                if secs < least {
                    format!("< {}", format_si(least, "s"))
                } else {
                    format_si(secs, "s")
                }
            })
        };
        match measure {
            Measure::Vpp => volts(Value::Pp),
            Measure::Mean => volts(Value::Mean),
            Measure::Min => volts(Value::Min),
            Measure::Max => volts(Value::Max),
            Measure::Rms => volts(Value::Rms),
            Measure::AcRms => volts(Value::AcRms),
            Measure::Level => Value::AcRms
                .of(values)
                .and_then(|volts| self.prefs.db_unit.level(volts))
                .map(|level| format!("{level:.1} {}", self.prefs.db_unit.label())),
            // Of the mean period: the mean of frequencies is not the
            // frequency of it.
            Measure::Freq => period.map(|period| format_si(1.0 / period, "Hz")),
            Measure::Period => period.map(|period| format_si(period, "s")),
            Measure::Duty => duty.map(|duty| format!("{:.1} %", duty * 100.0)),
            Measure::HighWidth => period
                .zip(duty)
                .map(|(period, duty)| format_si(period * duty, "s")),
            Measure::LowWidth => period
                .zip(duty)
                .map(|(period, duty)| format_si(period * (1.0 - duty), "s")),
            Measure::Rise => edge(Value::Rise),
            Measure::Fall => edge(Value::Fall),
            Measure::Thd => Value::Thd.of(values).map(format_distortion),
            Measure::ThdN => Value::ThdN.of(values).map(format_distortion),
        }
    }

    /// The menu of what the rows of the traces show.
    pub(super) fn measure_menu(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("Measure", |ui| {
            for measure in Measure::ALL {
                let mut on = self.prefs.measures.contains(&measure);
                if ui
                    .checkbox(&mut on, measure.label())
                    .on_hover_text(measure.hint())
                    .changed()
                {
                    self.prefs.measures = Measure::ALL
                        .into_iter()
                        .filter(|of| {
                            if *of == measure {
                                on
                            } else {
                                self.prefs.measures.contains(of)
                            }
                        })
                        .collect();
                }
            }
            ui.separator();
            ui.label("Level in");
            for unit in DbUnit::ALL {
                ui.radio_value(&mut self.prefs.db_unit, unit, unit.label())
                    .on_hover_text(db_unit_hint(unit));
            }
            ui.separator();
            ui.label("THD+N up to").on_hover_text(
                "The band THD+N is of ends here: nothing of what the samples have above \
                 it is in it, harmonics neither, which THD counts to half the rate. Two \
                 of them compare only over the same band, and half the rate is another \
                 at every time base. A signal above it has no THD+N.",
            );
            for limit in ThdNLimit::ALL {
                ui.radio_value(&mut self.prefs.thd_n_limit, limit, limit.label())
                    .on_hover_text(match limit {
                        ThdNLimit::None => "All the samples have.",
                        ThdNLimit::Khz20 => "What is heard, as audio analyzers have it.",
                        ThdNLimit::Khz22 => "What a CD has.",
                        ThdNLimit::Khz80 => "As amplifiers are measured.",
                    });
            }
        })
        .response
        .on_hover_text("What is measured of each trace.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widest_distortion() {
        for ratio in [1e-5, 0.0123, 0.0999, 0.5, 9.99] {
            assert!(format_distortion(ratio).len() <= widest(Measure::Thd).len());
        }
    }
}
