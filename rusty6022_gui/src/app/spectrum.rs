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
    /// Half the rate of the spectrum as it was drawn last, if there was
    /// one: the spans to choose are of that. It is of the capture, not of
    /// the settings, which may have changed since.
    half_rate: Option<f64>,
    /// Where the markers were drawn last while on the peak: they stay
    /// there when `To peak` is let go.
    on_peak: Option<[f64; 2]>,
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
            half_rate: None,
            on_peak: None,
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

/// The frequencies across the graph: from 0 Hz to `span`, evenly, or from
/// `from` to it by their logarithm.
#[derive(Clone, Copy)]
struct Axis {
    span: f64,
    from: Option<f64>,
}

impl Axis {
    /// Where a frequency is, in divisions from the left edge.
    fn div_of(self, frequency: f64) -> f32 {
        let part = match self.from {
            Some(from) => (frequency / from).log10() / (self.span / from).log10(),
            None => frequency / self.span,
        };
        part as f32 * H_DIVS
    }

    /// The frequency at so many divisions from the left edge.
    fn hz_of(self, div: f32) -> f64 {
        let part = (div / H_DIVS) as f64;
        match self.from {
            Some(from) => from * (self.span / from).powf(part),
            None => part * self.span,
        }
    }

    /// Where the lines across are, and what is told below of them. By
    /// the logarithm the lines are at 1 to 9 of each decade, the decades
    /// told, and 2 and 5 of them where there are few.
    fn lines(self) -> (Option<Vec<f32>>, Vec<(f32, String)>) {
        let Some(from) = self.from else {
            let labels = (0..=H_DIVS as usize)
                .step_by(2)
                .map(|div| {
                    let label = if div == 0 {
                        "0 Hz".to_owned()
                    } else {
                        format_si(self.hz_of(div as f32), "Hz")
                    };
                    (div as f32, label)
                })
                .collect();
            return (None, labels);
        };
        let few = (self.span / from).log10() < 2.5;
        let (mut lines, mut labels) = (Vec::new(), Vec::new());
        for decade in from.log10().floor() as i32..=self.span.log10().ceil() as i32 {
            for times in 1..=9 {
                let frequency = times as f64 * 10f64.powi(decade);
                let div = self.div_of(frequency);
                // The edges are lines as it is.
                if !(div > 0.0 && div < H_DIVS) {
                    continue;
                }
                lines.push(div);
                // Not next to an edge, where it would not fit.
                let told = times == 1 || (few && (times == 2 || times == 5));
                if told && div > 0.3 && div < H_DIVS - 0.3 {
                    labels.push((div, format_si(frequency, "Hz")));
                }
            }
        }
        (Some(lines), labels)
    }
}

/// How far a marker of the spectrum reaches for a peak, in points.
const MARKER_REACH: f64 = 4.0;

pub(super) const SPECTRUM_POINTS_HINT: &str = "FFT length. The capture is split into segments of this many samples whose spectra are averaged: fewer gives a smoother spectrum, more gives finer frequency resolution. 16384 is one FFT of the whole capture.";

const SPECTRUM_SPAN_HINT: &str = "Highest frequency shown, starting from 0 Hz; Full goes up to Nyquist. This only zooms the view; Points sets the resolution.";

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
        let mut x_lines = None;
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
        let mut levels_in = "dB";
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
            // By the logarithm from the first level above 0 Hz, which has
            // no place there: where the span has more than a few levels.
            let log = self.prefs.spectrum_log && span > 4.0 * spectrum.step;
            let axis = Axis {
                span,
                from: log.then_some(spectrum.step),
            };
            let x_of = |frequency: f64| axis.div_of(frequency);
            let y_of = |level: f32| (level + shift - bottom) / db_per_div;

            // Up to the first level past the span: the graph is clipped at
            // its edge.
            let shown = ((span / spectrum.step).ceil() as usize + 1).min(spectrum.db.len());
            lines.push(GraphLine {
                color: self.live(screen::color_of(trace.channel)),
                points: spectrum.db[..shown]
                    .iter()
                    .enumerate()
                    .skip(log as usize)
                    .map(|(bin, &level)| [x_of(bin as f64 * spectrum.step), y_of(level).max(0.0)])
                    .collect(),
            });
            (x_lines, x_labels) = axis.lines();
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
            // Markers not put anywhere are on the peak and on twice its
            // frequency, where its second harmonic is.
            let unplaced = match highest {
                Some((frequency, _)) => [frequency, (2.0 * frequency).min(span)],
                None => [span / 4.0, span / 2.0],
            };
            graph = Some((axis, bottom, unplaced));
            levels_in = db;
            if self.prefs.cursors_time_on {
                let places = self.prefs.spectrum_markers.unwrap_or(unplaced);
                // A marker holds onto the highest level within a few
                // points of it, of those that are drawn there: by the
                // logarithm they are closer the higher the frequency.
                let points_per_div = (size.x - 70.0).max(1.0) / H_DIVS;
                for (idx, place) in places.into_iter().enumerate() {
                    let at = place.clamp(axis.from.unwrap_or(0.0), span);
                    let apart = (x_of(at + spectrum.step) - x_of(at)) * points_per_div;
                    let reach = (MARKER_REACH / apart as f64).floor() as usize;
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
        self.spectrum.half_rate = spectrum
            .as_ref()
            .map(|spectrum| spectrum.step * (spectrum.db.len() - 1) as f64);
        self.spectrum.average = average;
        self.spectrum.averaged = averaged;
        self.spectrum.last = kept;
        self.spectrum.on_peak = graph.map(|(_, _, unplaced)| unplaced);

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
                x_lines: x_lines.as_deref(),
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
        // Under the pointer: the frequency and the level.
        if let (Some([x, y]), Some((axis, bottom, _))) = (action.pointer, graph) {
            self.pointed.push((
                super::IDLE_COLOR,
                format!(
                    "f {}   {:.1} {}",
                    format_si(axis.hz_of(x), "Hz"),
                    bottom + y * db_per_div,
                    levels_in
                ),
            ));
        }
        if told.is_none() {
            self.spectrum.marks.markers = [None, None];
        }
        self.spectrum.marks.levels = cursors_level.and_then(|_| {
            let (_, bottom, _) = graph?;
            Some(self.prefs.spectrum_levels.unwrap_or([
                bottom + (V_DIVS - 2.0) * db_per_div,
                bottom + (V_DIVS - 5.0) * db_per_div,
            ]))
        });
        // Dragged: put where they were dragged to, and the other where it
        // is shown.
        if let Some((axis, bottom, unplaced)) = graph {
            if let Some((idx, div)) = action.marker {
                let mut places = self.prefs.spectrum_markers.unwrap_or(unplaced);
                places[idx] = axis.hz_of(div);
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
            let hint = "Reference level at the top of the graph. Auto puts it just above \
                        the largest sine that fits the screen. Drag the scale on the left \
                        of the graph to move it; double-click there for Auto.";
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
                .on_hover_text("dB reference for the spectrum and the Level measurement.");
        });
    }

    /// The span chosen, if it is below `nyquist`: else all is shown.
    fn span_below(&self, nyquist: f64) -> Option<u32> {
        self.prefs
            .spectrum_span
            .filter(|&span| (span as f64) < nyquist)
    }

    /// Half the rate the spans are of: of the spectrum that is shown, of
    /// the time base where there is none.
    fn half_rate(&self) -> f64 {
        self.spectrum
            .half_rate
            .unwrap_or(self.prefs.settings.sampling().rate as f64 / 2.0)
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
        let nyquist = self.half_rate();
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
        let nyquist = self.half_rate();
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
        ui.checkbox(&mut self.prefs.spectrum_log, "Log")
            .on_hover_text(
                "Logarithmic frequency axis, each decade equally wide: useful for audio \
                 and anything measured in octaves.",
            );
    }

    /// What the markers of the spectrum read, and how far apart they are.
    pub(super) fn marker_readout(&mut self, ui: &mut egui::Ui) {
        let marks = &self.spectrum.marks;
        let unit = marks.unit;
        // Each in a place as wide as the widest it can read: `To peak`,
        // right of them, is not to move with every capture.
        for (idx, reading) in marks.markers.iter().enumerate() {
            let name = idx + 1;
            let widest = format!("M{name} 888.8 MHz  -888.8 {unit}");
            match reading {
                Some((frequency, level)) => fixed_label(
                    ui,
                    &widest,
                    egui::RichText::new(format!(
                        "M{name} {}  {level:.1} {unit}",
                        format_si(*frequency, "Hz")
                    )),
                ),
                None => fixed_label(
                    ui,
                    &widest,
                    egui::RichText::new(format!("M{name} —")).weak(),
                ),
            };
            ui.separator();
        }
        if let [Some((f1, l1)), Some((f2, l2))] = marks.markers {
            fixed_label(
                ui,
                "Δf -888.8 MHz",
                egui::RichText::new(format!("Δf {}", format_si(f2 - f1, "Hz"))),
            );
            ui.separator();
            fixed_label(
                ui,
                "ΔL -888.8 dB",
                egui::RichText::new(format!("ΔL {:.1} dB", l2 - l1)),
            );
            ui.separator();
        }
        // Let go, the markers stay where they were seen: a peak that
        // moves from capture to capture takes them along, and they are hard
        // to catch with the mouse.
        let on_peak = self.prefs.spectrum_markers.is_none();
        if ui
            .add_enabled(
                !on_peak || self.spectrum.on_peak.is_some(),
                egui::Button::new("To peak").selected(on_peak),
            )
            .on_hover_text(
                "When on, M1 tracks the highest peak and M2 its second harmonic. \
                 Turn off, or drag a marker, to keep them in place.",
            )
            .clicked()
        {
            self.prefs.spectrum_markers = if on_peak { self.spectrum.on_peak } else { None };
        }
    }
}

/// A label in a place as wide as `widest` is, whatever it reads.
fn fixed_label(ui: &mut egui::Ui, widest: &str, text: egui::RichText) {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let width = ui
        .painter()
        .layout_no_wrap(widest.to_owned(), font, Color32::WHITE)
        .size()
        .x;
    let size = egui::vec2(width, ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(
        size,
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_width(width);
            ui.label(text);
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis() {
        // Evenly: 0 Hz at the left edge, the span at the right.
        let even = Axis {
            span: 20_000.0,
            from: None,
        };
        assert_eq!(even.div_of(0.0), 0.0);
        assert_eq!(even.div_of(10_000.0), H_DIVS / 2.0);
        assert_eq!(even.hz_of(H_DIVS), 20_000.0);
        let (lines, labels) = even.lines();
        assert!(lines.is_none());
        assert_eq!(labels.len(), 6);
        assert_eq!(labels[0], (0.0, "0 Hz".to_owned()));

        // By the logarithm: each decade as wide as the next.
        let log = Axis {
            span: 20_000.0,
            from: Some(20.0),
        };
        assert_eq!(log.div_of(20.0), 0.0);
        assert!((log.div_of(20_000.0) - H_DIVS).abs() < 1e-4);
        let decade = log.div_of(2_000.0) - log.div_of(200.0);
        assert!((decade - H_DIVS / 3.0).abs() < 1e-4);
        for div in [0.0, 2.5, 7.0, 10.0] {
            assert!((log.div_of(log.hz_of(div)) - div).abs() < 1e-4);
        }
        // 0 Hz is left of all of it.
        assert!(log.div_of(0.0) < 0.0);
        let (lines, labels) = log.lines();
        // 30 to 90 Hz, 100 to 900 Hz, 1 to 9 kHz and 10 kHz: the ends are
        // the edges.
        assert_eq!(lines.unwrap().len(), 7 + 9 + 9 + 1);
        let told: Vec<&str> = labels.iter().map(|(_, label)| label.as_str()).collect();
        assert_eq!(told, ["100.0 Hz", "1.000 kHz", "10.00 kHz"]);
    }
}
