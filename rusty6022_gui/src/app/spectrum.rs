//! The view of the spectrum: the graph, its markers and cursors, and its
//! rows of choices.

use std::time::Instant;

use eframe::egui::{self, Color32};

use super::wheel::{Turned, stepped};
use super::{App, db_unit_hint};
use crate::analysis::{
    self, Math, MathOp, SPECTRUM_DB_PER_DIV, SPECTRUM_SPANS, Spectrum, SpectrumAverage,
};
use crate::format::format_si;
use crate::measure::{self, DbUnit};
use crate::screen::{self, Graph, GraphLine, MATH_CHANNEL, Trace};
use crate::settings::{H_DIVS, Settings, V_DIVS};

/// What the view keeps from one draw to the next.
pub(super) struct SpectrumState {
    /// The channel the spectrum is of, or `MATH_CHANNEL`.
    pub(super) channel: usize,
    /// Of how many captures the spectrum shown is the mean: 1 for the last
    /// one alone.
    pub(super) captures: usize,
    /// The level at the top of the spectrum as it was drawn last, and as
    /// it was when the levels began to be dragged.
    top: f32,
    drag_from: Option<f32>,
    /// What the markers and the cursors of levels read, for the rows of
    /// the cursors.
    pub(super) marks: SpectrumMarks,
    average: SpectrumAverage,
    /// The spectrum of the last capture alone, and what it was made of. It
    /// is made once, not every time the window is drawn.
    last: Option<(SpectrumOf, Option<Spectrum>)>,
    /// The capture the last spectrum in the mean is of, by `App::captures`,
    /// and what it was made of.
    pub(super) averaged: Option<(u64, AverageOf)>,
    /// The highest peak and what the markers read, told as the
    /// measurements are, and the capture and what else they were last
    /// added of.
    peak: measure::Readout,
    peak_of: Option<(u64, PeakOf)>,
}

impl Default for SpectrumState {
    fn default() -> Self {
        Self {
            channel: 1,
            captures: 1,
            top: 0.0,
            drag_from: None,
            marks: SpectrumMarks::default(),
            average: SpectrumAverage::default(),
            last: None,
            averaged: None,
            peak: measure::Readout::default(),
            peak_of: None,
        }
    }
}

/// What the spectrum of one capture is of: the capture, by
/// `App::captures`, the channel chosen, or `MATH_CHANNEL`, the samples
/// to the piece, the window and the settings its traces were decoded
/// with, the math among them.
#[derive(Clone, PartialEq)]
struct SpectrumOf {
    capture: u64,
    channel: usize,
    points: usize,
    window: analysis::Window,
    settings: Settings,
}

/// What the spectra in a mean are of: the channel, or `MATH_CHANNEL`, its
/// volts to the division, the math and the window.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct AverageOf {
    channel: usize,
    per_div: f32,
    math: MathOp,
    window: analysis::Window,
}

/// What the peak of a spectrum and the readings of its markers are of,
/// whatever the capture: what the spectrum is of, of how many captures it
/// is the mean, the span shown, and where the markers are if they are on.
#[derive(Clone, PartialEq)]
struct PeakOf {
    channel: usize,
    per_div: f32,
    captures: usize,
    points: usize,
    span: f64,
    window: analysis::Window,
    markers: Option<Option<[f64; 2]>>,
    settings: Settings,
}

/// What the markers of the spectrum read, as told: frequency and level in
/// `unit`; and the levels of its cursors.
#[derive(Default)]
pub(super) struct SpectrumMarks {
    pub(super) markers: [Option<(f64, f64)>; 2],
    pub(super) levels: Option<[f32; 2]>,
    pub(super) unit: &'static str,
}

/// How far a marker of the spectrum reaches for a peak, in points.
const MARKER_REACH: f64 = 4.0;

pub(super) const SPECTRUM_POINTS_HINT: &str = "The capture is cut into pieces of so many samples, each \
     half over the one before, and what is shown is the mean of their spectra. The \
     spectrum of noise is noise itself, and so is that of a stream of bits: the mean of \
     many pieces evens it out. Fewer points make more pieces and a calmer spectrum, more \
     points tell frequencies apart that are closer together. With 16384 it is one \
     spectrum of all of the capture. Samples that roll are fewer: theirs is of all there \
     are.";

const SPECTRUM_SPAN_HINT: &str = "Up to what frequency the spectrum is shown, from 0 Hz. Full \
     is up to half the sample rate, all that the samples hold. A span does not tell \
     frequencies apart that are closer together: Points does. It stays as it is when the \
     time base changes, and shows all where half the rate is less.";

/// Of how many captures the spectrum can be the mean.
pub(super) const SPECTRUM_CAPTURES: [usize; 4] = [1, 4, 16, 64];

pub(super) fn spectrum_captures_label(captures: usize) -> String {
    match captures {
        0 | 1 => "Off".to_owned(),
        captures => format!("{captures} captures"),
    }
}

impl App {
    /// The spectrum of one of the traces, and its highest peak.
    pub(super) fn spectrum_view(
        &mut self,
        ui: &mut egui::Ui,
        size: egui::Vec2,
        math: Option<&Math>,
        state: &str,
        state_color: Color32,
    ) {
        let db_per_div = self.prefs.spectrum_db_per_div;
        let window = self.prefs.spectrum_window;

        // Out of `self` while `source` has the traces of it.
        let mut average = std::mem::take(&mut self.spectrum.average);
        let mut averaged = self.spectrum.averaged;
        let mut kept = self.spectrum.last.take();

        // Of what there is, if what was chosen is not there.
        let source = if self.spectrum.channel == MATH_CHANNEL {
            math.map(|math| (&math.trace, math.per_div, math.unit))
        } else {
            None
        }
        .or_else(|| {
            let trace = self
                .trace_of(self.spectrum.channel)
                .or_else(|| self.traces.first())?;
            Some((trace, self.volts_of(trace.channel).per_div, "V"))
        });
        let time_scale = self.prefs.settings.time_scale.secs();
        let points = self.prefs.spectrum_points;
        let of_capture = |(trace, per_div, _): (&Trace, f32, &str)| {
            let values: Vec<f32> = trace.whole.iter().map(|div| div * per_div).collect();
            analysis::spectrum_of_pieces(
                &values,
                trace.per_div as f64 / time_scale,
                points,
                self.prefs.spectrum_window,
            )
        };
        let spectrum = if self.spectrum.captures <= 1 {
            average.clear();
            averaged = None;
            let made_of = SpectrumOf {
                capture: self.captures,
                channel: self.spectrum.channel,
                points,
                window,
                settings: self.prefs.settings.clone(),
            };
            match kept.take() {
                Some((of, spectrum)) if of == made_of => {
                    kept = Some((of, spectrum.clone()));
                    spectrum
                }
                _ => {
                    let spectrum = source.and_then(of_capture);
                    kept = Some((made_of, spectrum.clone()));
                    spectrum
                }
            }
        } else if let Some(source) = source {
            // Each capture that is drawn goes into the mean once. It starts
            // anew only when it would be of something else.
            let made_of = AverageOf {
                channel: source.0.channel,
                per_div: source.1,
                math: self.prefs.settings.math,
                window,
            };
            let (last, last_made_of) = averaged.unzip();
            let new = last != Some(self.captures);
            let other = last_made_of != Some(made_of);
            if other {
                average.clear();
            }
            if (new || other)
                && let Some(spectrum) = of_capture(source)
            {
                average.add(&spectrum, self.spectrum.captures);
            }
            averaged = Some((self.captures, made_of));
            average.spectrum()
        } else {
            None
        };
        let average_count = average.count();

        let mut lines = Vec::new();
        let mut mark = None;
        let mut x_labels = Vec::new();
        let mut y_labels = Vec::new();
        let mut caption = "Spectrum".to_owned();
        // The unit of the levels, what the spectrum is of and its peak.
        let mut peak = None;
        let mut drawn_top = None;
        // Where the markers and the cursors of levels are on the graph, and
        // what each marker reads there; the span and the bottom of it.
        let mut markers = None;
        let mut marked = [None; 2];
        let mut readings = [None; 2];
        let mut cursors_level = None;
        let mut graph = None;
        if let (Some((trace, per_div, unit)), Some(spectrum)) = (source, &spectrum) {
            let name = if trace.channel == MATH_CHANNEL {
                "Math".to_owned()
            } else {
                format!("CH{}", trace.channel)
            };
            // The levels are of one volt RMS. In the unit chosen only if
            // it is volts.
            let (db, shift) = self.db_of(unit);
            // The largest sine the screen takes, four divisions of
            // amplitude, is to stay below the top.
            let full =
                20.0 * (V_DIVS / 2.0 * per_div * std::f32::consts::FRAC_1_SQRT_2).log10() + shift;
            let top = self
                .prefs
                .spectrum_ref
                .unwrap_or((full / db_per_div).ceil() * db_per_div);
            drawn_top = Some(top);
            let bottom = top - V_DIVS * db_per_div;
            let nyquist = spectrum.step * (spectrum.db.len() - 1) as f64;
            let span = self.span_below(nyquist).map_or(nyquist, f64::from);
            let x_of = |frequency: f64| (frequency / span) as f32 * H_DIVS;
            let y_of = |level: f32| (level + shift - bottom) / db_per_div;

            // Up to the first level past the span: the graph is clipped at
            // its edge.
            let shown = ((span / spectrum.step).ceil() as usize + 1).min(spectrum.db.len());
            lines.push(GraphLine {
                color: screen::color_of(trace.channel),
                points: spectrum.db[..shown]
                    .iter()
                    .enumerate()
                    .map(|(bin, &level)| [x_of(bin as f64 * spectrum.step), y_of(level).max(0.0)])
                    .collect(),
            });
            for div in (0..=H_DIVS as usize).step_by(2) {
                let frequency = span * div as f64 / H_DIVS as f64;
                let label = if div == 0 {
                    "0 Hz".to_owned()
                } else {
                    format_si(frequency, "Hz")
                };
                x_labels.push((div as f32, label));
            }
            for div in 0..=V_DIVS as usize {
                let level = bottom + div as f32 * db_per_div;
                y_labels.push((div as f32, format!("{:.0}", level)));
            }
            caption = format!(
                "Spectrum of {}    {} dB/div, in {}    {}",
                name,
                db_per_div,
                db,
                format_si(nyquist * 2.0, "Sa/s"),
            );
            let pieces = analysis::pieces(trace.whole.len(), points);
            if pieces > 1 {
                caption += &format!("    {pieces} pieces of {points}");
            }
            if self.spectrum.captures > 1 {
                caption += &format!(
                    "    mean of {} of {}",
                    average_count, self.spectrum.captures
                );
            }
            // The highest of what is shown.
            let highest = spectrum.peak_below(span);
            if let Some((frequency, level)) = highest {
                mark = Some([x_of(frequency), y_of(level)]);
            }
            graph = Some((span, bottom));
            if self.prefs.cursors_time_on {
                let places = self
                    .prefs
                    .spectrum_markers
                    .unwrap_or([span / 4.0, span / 2.0]);
                // A marker holds onto the highest level within a few
                // points of it, of those that are drawn there.
                let bins = span / spectrum.step;
                let points_per_bin = (size.x - 70.0).max(1.0) as f64 / bins;
                let reach = (MARKER_REACH / points_per_bin).floor() as usize;
                for (idx, place) in places.into_iter().enumerate() {
                    let at = place.min(span);
                    readings[idx] = spectrum.peak_near(at, reach);
                    marked[idx] = readings[idx]
                        .map(|(frequency, level)| [x_of(frequency), y_of(level).max(0.0)]);
                }
                markers = Some(places.map(|place| x_of(place.min(span))));
            }
            if self.prefs.cursors_level_on {
                let levels = self
                    .prefs
                    .spectrum_levels
                    .unwrap_or([top - 2.0 * db_per_div, top - 5.0 * db_per_div]);
                cursors_level = Some(levels.map(|level| (level - bottom) / db_per_div));
            }
            let made_of = PeakOf {
                channel: trace.channel,
                per_div,
                captures: self.spectrum.captures,
                points,
                span,
                window,
                markers: self
                    .prefs
                    .cursors_time_on
                    .then_some(self.prefs.spectrum_markers),
                settings: self.prefs.settings.clone(),
            };
            peak = Some((db, shift, made_of, highest));
        }

        if let Some(top) = drawn_top {
            self.spectrum.top = top;
        }
        self.spectrum.average = average;
        self.spectrum.averaged = averaged;
        self.spectrum.last = kept;

        // Told as the measurements are, three times a second: the mark on
        // the graph stays with the line drawn.
        let told = peak.and_then(|(db, shift, made_of, peak)| {
            let channel = made_of.channel;
            let of = (self.captures, made_of);
            if self.spectrum.peak_of.as_ref() != Some(&of) {
                if self
                    .spectrum
                    .peak_of
                    .as_ref()
                    .is_none_or(|(_, made_of)| *made_of != of.1)
                {
                    self.spectrum.peak.clear();
                }
                // The peak, then what each marker reads.
                let values = [peak, readings[0], readings[1]]
                    .into_iter()
                    .flat_map(|reading| match reading {
                        Some((frequency, level)) => [Some(frequency), Some(level as f64)],
                        None => [None, None],
                    })
                    .collect();
                self.spectrum.peak.add(vec![(channel, values)]);
                self.spectrum.peak_of = Some(of);
            }
            if let Some(due) = self.spectrum.peak.update(Instant::now()) {
                ui.ctx().request_repaint_after(due);
            }
            let values = self.spectrum.peak.row(channel)?;
            let reads = |at: usize| {
                self.prefs
                    .cursors_time_on
                    .then_some((values[at]?, values[at + 1]? + shift as f64))
            };
            self.spectrum.marks.markers = [reads(2), reads(4)];
            self.spectrum.marks.unit = db;
            Some(format!(
                "Peak {}   {:.1} {}",
                format_si(values[0]?, "Hz"),
                values[1]? + shift as f64,
                db
            ))
        });

        let action = screen::show_graph(
            ui,
            size,
            &Graph {
                h_divs: H_DIVS as usize,
                v_divs: V_DIVS as usize,
                square: false,
                axes: false,
                lines: &lines,
                mark,
                mark_label: told.as_deref(),
                x_labels: &x_labels,
                y_labels: &y_labels,
                message: lines.is_empty().then_some("No data captured yet."),
                caption: &caption,
                state,
                state_color,
                levels_movable: !lines.is_empty(),
                markers,
                marked,
                cursors_level,
            },
        );
        if action.over {
            self.turned = Some(Turned::Span);
        }
        if told.is_none() {
            self.spectrum.marks.markers = [None, None];
        }
        self.spectrum.marks.levels = cursors_level.and_then(|_| {
            let (_, bottom) = graph?;
            Some(self.prefs.spectrum_levels.unwrap_or([
                bottom + (V_DIVS - 2.0) * db_per_div,
                bottom + (V_DIVS - 5.0) * db_per_div,
            ]))
        });
        // Dragged: put where they were dragged to, and the other where it
        // is shown.
        if let Some((span, bottom)) = graph {
            if let Some((idx, div)) = action.marker {
                let mut places = self
                    .prefs
                    .spectrum_markers
                    .unwrap_or([span / 4.0, span / 2.0]);
                places[idx] = div as f64 / H_DIVS as f64 * span;
                self.prefs.spectrum_markers = Some(places);
            }
            if let Some((idx, div)) = action.cursor_level {
                let mut levels = self.prefs.spectrum_levels.unwrap_or([
                    bottom + (V_DIVS - 2.0) * db_per_div,
                    bottom + (V_DIVS - 5.0) * db_per_div,
                ]);
                levels[idx] = bottom + div * db_per_div;
                self.prefs.spectrum_levels = Some(levels);
            }
        }
        // The levels are dragged in steps of a division, from where they
        // were when that began; a double click has them fit the trace.
        match action.levels {
            Some(Some(divs)) => {
                let from = *self.spectrum.drag_from.get_or_insert(self.spectrum.top);
                self.prefs.spectrum_ref = Some(from - divs.round() * db_per_div);
            }
            Some(None) => {
                self.prefs.spectrum_ref = None;
                self.spectrum.drag_from = None;
            }
            None => self.spectrum.drag_from = None,
        }
    }

    /// The unit of levels of the spectrum of what is in `unit`, and what is
    /// added to those in dB of one of it to have them so: of volts in the
    /// one chosen, of anything else in dB of one of it.
    fn db_of(&self, unit: &str) -> (&'static str, f32) {
        if unit == "V" {
            (
                self.prefs.db_unit.label(),
                self.prefs.db_unit.of_dbv() as f32,
            )
        } else {
            ("dB", 0.0)
        }
    }

    /// The second row of the spectrum: its window and its levels.
    pub(super) fn spectrum_row(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Window");
            egui::ComboBox::from_id_salt("spectrum_window")
                .selected_text(self.prefs.spectrum_window.label())
                .show_ui(ui, |ui| {
                    for window in analysis::Window::ALL {
                        ui.selectable_value(
                            &mut self.prefs.spectrum_window,
                            window,
                            window.label(),
                        )
                        .on_hover_text(window.hint());
                    }
                })
                .response
                .on_hover_text(self.prefs.spectrum_window.hint());
            ui.separator();
            ui.label("Scale");
            egui::ComboBox::from_id_salt("spectrum_db_per_div")
                .width(64.0)
                .selected_text(format!("{} dB/div", self.prefs.spectrum_db_per_div))
                .show_ui(ui, |ui| {
                    for db in SPECTRUM_DB_PER_DIV {
                        ui.selectable_value(
                            &mut self.prefs.spectrum_db_per_div,
                            db,
                            format!("{db} dB/div"),
                        );
                    }
                });
            ui.separator();
            let hint = "The level at the top of the graph. Auto has the largest sine the \
                        screen takes below it. Drag the levels on the left of the graph to \
                        move them; a double click there is Auto.";
            ui.label("Top").on_hover_text(hint);
            let mut auto = self.prefs.spectrum_ref.is_none();
            if ui.checkbox(&mut auto, "Auto").on_hover_text(hint).changed() {
                self.prefs.spectrum_ref = (!auto).then_some(self.spectrum.top);
            }
            if let Some(top) = &mut self.prefs.spectrum_ref {
                let step = self.prefs.spectrum_db_per_div as f64;
                ui.add(
                    egui::DragValue::new(top)
                        .speed(step / 4.0)
                        .range(-200.0..=100.0)
                        .custom_formatter(|value, _| format!("{value:.0}"))
                        .custom_parser(|text| text.trim().parse().ok()),
                )
                .on_hover_text(hint);
            }
            ui.separator();
            ui.label("Unit");
            egui::ComboBox::from_id_salt("db_unit")
                .width(56.0)
                .selected_text(self.prefs.db_unit.label())
                .show_ui(ui, |ui| {
                    for unit in DbUnit::ALL {
                        ui.selectable_value(&mut self.prefs.db_unit, unit, unit.label())
                            .on_hover_text(db_unit_hint(unit));
                    }
                })
                .response
                .on_hover_text(
                    "What the levels of the spectrum of volts are of, and those the \
                     measurements tell.",
                );
        });
    }

    /// The span chosen, if it is below `nyquist`: else all is shown.
    fn span_below(&self, nyquist: f64) -> Option<u32> {
        self.prefs
            .spectrum_span
            .filter(|&span| (span as f64) < nyquist)
    }

    /// The spans there are to choose at the rate of the time base, the
    /// widest first: all of it, and those below half the rate. Less than a
    /// hundredth of the rate is a few levels of it.
    fn spans(nyquist: f64) -> Vec<Option<u32>> {
        std::iter::once(None)
            .chain(
                SPECTRUM_SPANS
                    .into_iter()
                    .filter(|&span| (span as f64) < nyquist && span as f64 >= nyquist / 100.0)
                    .rev()
                    .map(Some),
            )
            .collect()
    }

    /// The span `by` steps narrower than it is, as far as there are any.
    pub(super) fn step_span(&mut self, by: i32) {
        let nyquist = self.prefs.settings.sampling().rate as f64 / 2.0;
        let spans = Self::spans(nyquist);
        let now = self.span_below(nyquist);
        // One that is not offered at this rate, too narrow for it, is the
        // narrowest there is.
        let at = spans
            .iter()
            .position(|span| *span == now)
            .unwrap_or(spans.len() - 1);
        self.prefs.spectrum_span = spans[stepped(spans.len(), at, by)];
    }

    /// The choice of the span of the spectrum, of those that fit the rate
    /// of the time base.
    pub(super) fn span_choice(&mut self, ui: &mut egui::Ui) {
        let nyquist = self.prefs.settings.sampling().rate as f64 / 2.0;
        let label =
            |span: Option<u32>| span.map_or("Full".to_owned(), |hz| format_si(hz as f64, "Hz"));
        ui.label("Span").on_hover_text(SPECTRUM_SPAN_HINT);
        egui::ComboBox::from_id_salt("spectrum_span")
            .width(72.0)
            .selected_text(label(self.span_below(nyquist)))
            .show_ui(ui, |ui| {
                for span in Self::spans(nyquist) {
                    ui.selectable_value(&mut self.prefs.spectrum_span, span, label(span));
                }
            })
            .response
            .on_hover_text(SPECTRUM_SPAN_HINT);
    }

    /// What the markers of the spectrum read, and how far apart they are.
    pub(super) fn marker_readout(&self, ui: &mut egui::Ui) {
        let marks = &self.spectrum.marks;
        let unit = marks.unit;
        for (idx, reading) in marks.markers.iter().enumerate() {
            match reading {
                Some((frequency, level)) => ui.label(format!(
                    "M{} {}  {level:.1} {unit}",
                    idx + 1,
                    format_si(*frequency, "Hz")
                )),
                None => ui.weak(format!("M{} —", idx + 1)),
            };
            ui.separator();
        }
        if let [Some((f1, l1)), Some((f2, l2))] = marks.markers {
            ui.label(format!("Δf {}", format_si(f2 - f1, "Hz")));
            ui.separator();
            ui.label(format!("ΔL {:.1} dB", l2 - l1));
        }
    }
}
