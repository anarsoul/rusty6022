//! The oscilloscope screen: decoding of captured data and painting.

use eframe::egui::{
    self, Align2, Color32, FontId, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, pos2,
    vec2,
};

use crate::device::Frame;
use crate::histogram::{self, Histogram};
use crate::settings::{H_DIVS, Settings, TimeScale, UNITS_PER_DIV, V_DIVS};

pub const CHANNEL_COLORS: [Color32; 2] = [
    Color32::from_rgb(0xf5, 0xd5, 0x47),
    Color32::from_rgb(0x4f, 0xc3, 0xf7),
];

const BACKGROUND: Color32 = Color32::from_rgb(0x0b, 0x0f, 0x12);
const GRID: Color32 = Color32::from_rgb(0x2a, 0x33, 0x3a);
const AXIS: Color32 = Color32::from_rgb(0x55, 0x63, 0x6e);
const TEXT: Color32 = Color32::from_rgb(0xc8, 0xd0, 0xd6);
pub const CURSOR_COLOR: Color32 = Color32::from_rgb(0xe8, 0x8a, 0xd8);
pub const MATH_COLOR: Color32 = Color32::from_rgb(0xff, 0x8a, 0x65);

/// The channel number of the trace that is computed from the channels.
pub const MATH_CHANNEL: usize = 3;

pub struct Trace {
    /// 1-based channel number.
    pub channel: usize,
    /// The samples on the screen, in divisions from its vertical centre.
    pub divs: Vec<f32>,
    /// Samples per horizontal division.
    pub per_div: f32,
    /// Where the first sample is, in divisions from the left edge of the
    /// screen. Not on it if the edge is between two samples: a little to the
    /// left then.
    pub start_div: f32,
    /// The curve through the samples, `curve_step` points from one sample
    /// to the next, the first one on the first sample. Empty if the samples
    /// are close enough to do without.
    pub curve: Vec<f32>,
    pub curve_step: usize,
    /// All the samples of the capture, those beyond the screen included.
    pub whole: Vec<f32>,
    /// Peak detect: the least and the most of what the device sampled for
    /// each of `divs`, in divisions as they are. Empty otherwise.
    pub band: Vec<[f32; 2]>,
}

/// Samples this many per division or more need no curve between them.
const DENSE_PER_DIV: f32 = 100.0;

/// How many samples on each side of a point of the curve take part in it.
const KERNEL_REACH: isize = 8;

/// sin(pi x) / (pi x)
fn sinc(x: f32) -> f32 {
    if x.abs() < 1e-6 {
        1.0
    } else {
        let x = x * std::f32::consts::PI;
        x.sin() / x
    }
}

/// The signal between the samples `first` to `first + count - 1`, with
/// `step` points from one sample to the next.
///
/// A signal that has nothing at half the sample rate and above is the sum of
/// a sin(x)/x around each of its samples. That reaches endlessly far, so it
/// is cut off, softly, after `KERNEL_REACH` samples: the Lanczos kernel. The
/// samples before `first` and after the last take part, as far as there are
/// any.
fn interpolate(samples: &[f32], first: usize, count: usize, step: usize) -> Vec<f32> {
    if count == 0 || step == 0 || first + count > samples.len() {
        return Vec::new();
    }
    // The weights are the same for every point at the same place between
    // two samples: they are made once for each such place, not for each
    // point, which is two sines for every sample that takes part in it.
    const TAPS: usize = 2 * KERNEL_REACH as usize;
    let kernels: Vec<[f32; TAPS]> = (1..step)
        .map(|place| {
            let fraction = place as f32 / step as f32;
            let mut kernel = [0.0; TAPS];
            for (weight, tap) in kernel.iter_mut().zip((1 - KERNEL_REACH)..=KERNEL_REACH) {
                let distance = fraction - tap as f32;
                *weight = sinc(distance) * sinc(distance / KERNEL_REACH as f32);
            }
            // The cut off kernel does not quite add up to one.
            let sum: f32 = kernel.iter().sum();
            kernel.map(|weight| weight / sum)
        })
        .collect();
    let last = samples.len() as isize - 1;
    let reach = KERNEL_REACH as usize;
    (0..(count - 1) * step + 1)
        .map(|point| {
            let base = first + point / step;
            if point % step == 0 {
                return samples[base];
            }
            let kernel = &kernels[point % step - 1];
            if base + 1 >= reach && base + reach < samples.len() {
                let taps = &samples[base + 1 - reach..=base + reach];
                return taps.iter().zip(kernel).map(|(s, w)| s * w).sum();
            }
            // Near an end of the samples: the one at the end stands for
            // those there are none of beyond it.
            kernel
                .iter()
                .zip((1 - KERNEL_REACH)..=KERNEL_REACH)
                .map(|(weight, tap)| {
                    samples[(base as isize + tap).clamp(0, last) as usize] * weight
                })
                .sum()
        })
        .collect()
}

impl Trace {
    /// The least, the most and the mean of what is on the screen. With a
    /// band the least and the most are of that: of what the device
    /// sampled, not of the means shown.
    pub fn min_max_mean(&self) -> Option<(f32, f32, f32)> {
        if self.divs.is_empty() {
            return None;
        }
        let mut min = f32::INFINITY;
        let mut max = f32::NEG_INFINITY;
        let mut sum = 0.0;
        for &v in &self.divs {
            min = min.min(v);
            max = max.max(v);
            sum += v;
        }
        for [least, most] in &self.band {
            min = min.min(*least);
            max = max.max(*most);
        }
        Some((min, max, sum / self.divs.len() as f32))
    }

    /// Halfway between the least and the most of the samples: where a
    /// trigger level is passed by all there is of the signal. Not of the
    /// band: the trigger is found in the means, which may never be where
    /// the middle of what the device sampled is.
    pub fn middle(&self) -> Option<f32> {
        let least = self.divs.iter().copied().reduce(f32::min)?;
        let most = self.divs.iter().copied().reduce(f32::max)?;
        Some((least + most) / 2.0)
    }

    /// Where `values` are on the screen if there are `per_div` of them to
    /// the division, the first one on the first sample: in divisions, from
    /// the left edge and from the vertical centre.
    fn placed<'a>(&self, values: &'a [f32], per_div: f32) -> impl Iterator<Item = [f32; 2]> + 'a {
        let start_div = self.start_div;
        values
            .iter()
            .enumerate()
            .map(move |(i, &div)| [start_div + i as f32 / per_div, div])
    }

    /// Where the samples are on the screen.
    pub fn samples(&self) -> impl Iterator<Item = [f32; 2]> + '_ {
        self.placed(&self.divs, self.per_div)
    }

    /// The line that is drawn for the trace: with `smooth` the curve
    /// through the samples if there is one, straight from sample to sample
    /// otherwise.
    pub fn line(&self, smooth: bool) -> impl Iterator<Item = [f32; 2]> + '_ {
        if smooth && !self.curve.is_empty() {
            self.placed(&self.curve, self.per_div * self.curve_step as f32)
        } else {
            self.placed(&self.divs, self.per_div)
        }
    }
}

/// How far past an edge of the screen a sample is beyond it, in
/// divisions: one on the edge is not.
const BEYOND: f32 = 0.02;

/// The arrows that tell a trace is beyond an edge are no closer to one
/// another than this, in points.
const ARROW_SPACING: f32 = 24.0;

/// Where a trace is beyond the top and beyond the bottom of a screen
/// `h_divs` wide: the middle of each run of its samples that are, in
/// divisions from the left edge. Of the band of Peak detect as well.
fn beyond(trace: &Trace, h_divs: f32) -> [Vec<f32>; 2] {
    let limit = V_DIVS / 2.0 + BEYOND;
    let mut runs = [Vec::new(), Vec::new()];
    let mut open: [Option<[f32; 2]>; 2] = [None; 2];
    for (i, [x, div]) in trace.samples().enumerate() {
        if !(0.0..=h_divs).contains(&x) {
            continue;
        }
        let [least, most] = trace.band.get(i).copied().unwrap_or([div, div]);
        let is = [most.max(div) > limit, least.min(div) < -limit];
        for side in 0..2 {
            match (&mut open[side], is[side]) {
                (Some([_, to]), true) => *to = x,
                (None, true) => open[side] = Some([x, x]),
                (Some([from, to]), false) => {
                    runs[side].push((*from + *to) / 2.0);
                    open[side] = None;
                }
                (None, false) => {}
            }
        }
    }
    for side in 0..2 {
        if let Some([from, to]) = open[side] {
            runs[side].push((from + to) / 2.0);
        }
    }
    runs
}

/// Makes a trace of each channel of what was captured, as the settings
/// have it on the screen: the volts at the scale and the position of the
/// channel, the trigger point where it is set to be. Both are of this
/// program alone, so a capture can be moved and scaled after it was made.
///
/// A capture is more than the screen shows: what is beyond is left out,
/// but for its part in the curve through the samples that are on it.
/// Samples that roll end at the right edge.
/// A part of the screen shown larger below it, as a faster time base.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Zoom {
    pub time_scale: TimeScale,
    /// Where its centre is, in divisions of the screen from its centre.
    pub centre_div: f32,
}

impl Zoom {
    /// How many divisions of the screen it shows to the side of its
    /// centre, at the time base of the screen.
    pub fn half_width(self, screen: TimeScale) -> f32 {
        H_DIVS / 2.0 * (self.time_scale.secs() / screen.secs()) as f32
    }
}

/// The traces of the screen.
pub fn decode(frame: &Frame, settings: &Settings) -> Vec<Trace> {
    decode_zoom(frame, settings, None)
}

/// The traces of the screen, or of the part of it the zoom shows.
pub fn decode_zoom(frame: &Frame, settings: &Settings, zoom: Option<Zoom>) -> Vec<Trace> {
    let rate = frame.config.sampling.rate as f64;
    let screen_per_div = (rate * settings.time_scale.secs()) as f32;
    let per_div = (rate
        * zoom
            .map_or(settings.time_scale, |zoom| zoom.time_scale)
            .secs()) as f32;
    frame
        .channels
        .iter()
        // A channel that was turned off since is not shown.
        .filter(|(channel, _)| {
            settings
                .channels
                .get(channel.wrapping_sub(1))
                .is_some_and(|of| of.enabled)
        })
        .map(|(channel, volts)| {
            let of = &settings.channels[channel - 1];
            let per_volt = 1.0 / of.scale.volts();
            let div = |volts: &f32| volts * per_volt + of.offset_div;
            let divs: Vec<f32> = volts.iter().map(div).collect();
            let extremes = frame
                .extremes
                .iter()
                .find(|(of, _)| of == channel)
                .map(|(_, extremes)| extremes);
            // In samples, the edges of the screen need not be on one, nor
            // the left one in the capture.
            let screen_left = if frame.config.roll {
                divs.len() as f32 - 1.0 - H_DIVS * screen_per_div
            } else {
                frame.trigger_at - (H_DIVS / 2.0 + settings.time_offset_div) * screen_per_div
            };
            let centre = screen_left
                + (H_DIVS / 2.0 + zoom.map_or(0.0, |zoom| zoom.centre_div)) * screen_per_div;
            let left = centre - H_DIVS / 2.0 * per_div;
            let right = left + H_DIVS * per_div;
            let end = (right.ceil().max(0.0) as usize + 1).min(divs.len());
            let first = (left.floor().max(0.0) as usize).min(end);
            let curve_step = if per_div < DENSE_PER_DIV {
                (DENSE_PER_DIV / per_div).ceil() as usize
            } else {
                0
            };
            Trace {
                channel: *channel,
                curve: interpolate(&divs, first, end - first, curve_step),
                curve_step,
                divs: divs[first..end].to_vec(),
                per_div,
                start_div: (first as f32 - left) / per_div,
                band: extremes.map_or(Vec::new(), |[least, most]| {
                    (first..end.min(least.len()).min(most.len()))
                        .map(|i| [div(&least[i]), div(&most[i])])
                        .collect()
                }),
                whole: divs,
            }
        })
        .collect()
}

pub struct Marker {
    /// 1-based channel number, selects the colour.
    pub channel: usize,
    /// Position in divisions from the vertical centre.
    pub div: f32,
    /// What it is at, told next to it while it is pointed at or dragged.
    pub told: String,
}

/// What a marker is at, on the screen next to it, `right` for one at the
/// right edge: above its line, below it where that is off the screen.
fn tell(painter: &Painter, rect: Rect, y: f32, right: bool, text: &str, color: Color32) {
    let galley = painter.layout_no_wrap(text.to_owned(), FontId::proportional(12.0), color);
    let size = galley.size();
    let x = if right {
        rect.right() - 6.0 - size.x
    } else {
        rect.left() + 6.0
    };
    let above = y - 4.0 - size.y;
    let at = pos2(x, if above < rect.top() { y + 4.0 } else { above });
    painter.rect_filled(Rect::from_min_size(at, size).expand(2.0), 2.0, BACKGROUND);
    painter.galley(at, galley, color);
}

pub struct ScreenInfo<'a> {
    pub traces: &'a [Trace],
    /// The trace computed from those, if there is one.
    pub math: Option<&'a Trace>,
    /// Horizontal divisions shown.
    pub h_divs: usize,
    /// Zero level of each enabled channel, shown on the left edge.
    pub offsets: &'a [Marker],
    /// Trigger level, shown on the right edge.
    pub trigger: Option<Marker>,
    /// Horizontal position of the trigger point, in divisions from the
    /// centre, shown on the top edge if it is on the screen.
    /// Samples that roll have none.
    pub time_div: Option<f32>,
    /// The part of the screen the zoom shows, from and to, in divisions
    /// from the centre.
    pub zoom: Option<[f32; 2]>,
    /// Time cursors, in divisions from the centre, if shown.
    pub cursors_time: Option<[f32; 2]>,
    /// Voltage cursors, in divisions from the centre, if shown.
    pub cursors_level: Option<[f32; 2]>,
    /// Draw the curve through the samples where a trace has one, not
    /// straight lines from sample to sample.
    pub smooth: bool,
    /// The traces of the captures before, as a picture of all the
    /// divisions of the screen: see [`crate::retain`].
    pub retained: Option<egui::TextureId>,
    /// The last capture is in that picture, in a colour for how often its
    /// places are passed: it is not drawn over it in the colour of its
    /// channel.
    pub retained_alone: bool,
    /// How often each trace is at each level, drawn in a strip right of
    /// the screen; by the logarithm of that with `histogram_log`.
    pub histogram: Option<&'a Histogram>,
    pub histogram_log: bool,
    /// The traces are of no device any more: drawn dim.
    pub stale: bool,
    /// Text in the top left corner.
    pub caption: &'a str,
    /// Text in the top right corner.
    pub state: &'a str,
    pub state_color: Color32,
}

/// What the user moved on the screen, in divisions from the centre.
#[derive(Default)]
pub struct ScreenAction {
    /// 1-based channel number and its new position.
    pub channel_offset: Option<(usize, f32)>,
    pub trigger_level: Option<f32>,
    pub time_div: Option<f32>,
    /// Where the part the zoom shows was dragged to: its centre, in
    /// divisions from that of the screen.
    pub zoom_centre: Option<f32>,
    /// Which of the time cursors and its new position.
    pub cursor_time: Option<(usize, f32)>,
    /// Which of the voltage cursors and its new position.
    pub cursor_level: Option<(usize, f32)>,
    /// What of the screen the pointer is over, for the wheel.
    pub over: Option<Over>,
    /// Where on the graticule the pointer is, across and up.
    pub pointer: Option<[f32; 2]>,
    /// The marker of the trigger point, in the header above the
    /// graticule: the caller paints it after all it adds to the header,
    /// so that nothing there covers it.
    pub trigger_mark: Option<Shape>,
}

/// What of a screen the pointer is over.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Over {
    Screen,
    /// The marker of a channel, 1-based, at the left edge.
    Channel(usize),
}

/// Width of the strip of the histogram, and the room left for the marker
/// of the trigger level between it and the graticule.
const HISTOGRAM_WIDTH: f32 = 90.0;
const MARKER_ROOM: f32 = 20.0;

/// The bars of the histogram, from the left edge of its strip, at the
/// levels of the screen: the longest of all as wide as the strip. On a
/// background of their own, nothing under them. Dim as the traces are
/// if they are `stale`.
fn draw_histogram(painter: &Painter, strip: Rect, histogram: &Histogram, log: bool, stale: bool) {
    painter.rect_filled(strip, 0.0, HISTOGRAM_BACKGROUND);
    let div_h = strip.height() / V_DIVS;
    let y_of = |div: f32| strip.center().y - div * div_h;
    let grid = Stroke::new(1.0, GRID);
    for i in 1..V_DIVS as usize {
        painter.hline(strip.x_range(), strip.top() + i as f32 * div_h, grid);
    }
    painter.hline(strip.x_range(), strip.center().y, Stroke::new(1.0, AXIS));
    let bars: Vec<(usize, Vec<histogram::Bar>)> = histogram
        .traces()
        .iter()
        .map(|counts| (counts.channel, counts.bars(div_h)))
        .collect();
    let longest = bars
        .iter()
        .flat_map(|(_, bars)| bars.iter().map(histogram::density))
        .fold(0.0, f32::max);
    // Opaque enough to read, and two channels show through each other.
    let alpha = if bars.len() > 1 { 0.75 } else { 1.0 };
    for (channel, bars) in &bars {
        let color = color_of(*channel).gamma_multiply(if stale { STALE * alpha } else { alpha });
        for bar in bars {
            let length = histogram::length(bar, longest, log) * strip.width();
            if length <= 0.0 {
                continue;
            }
            // At least two points high, or the rare level and the one
            // a signal settles at would not be seen.
            let (top, bottom) = (y_of(bar.to), y_of(bar.from));
            let middle = (top + bottom) / 2.0;
            let half = ((bottom - top) / 2.0).max(1.0);
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(strip.left(), (middle - half).max(strip.top())),
                    pos2(strip.left() + length, (middle + half).min(strip.bottom())),
                ),
                0.0,
                color,
            );
        }
    }
    painter.rect_stroke(strip, 0.0, Stroke::new(1.0, AXIS), StrokeKind::Outside);
}

/// Behind the histogram: a little lighter than the screen, to tell the
/// strip from it.
const HISTOGRAM_BACKGROUND: Color32 = Color32::from_rgb(0x14, 0x17, 0x1c);

/// Samples at least this far apart, in points, are marked with a dot.
const DOT_SPACING: f32 = 6.0;

/// Half the width of the strip along a cursor that takes the mouse.
const CURSOR_REACH: f32 = 5.0;

/// Half the size of the area around a marker that takes the mouse.
const HANDLE_REACH: f32 = 9.0;

/// Makes the marker at `at` draggable along one axis. Returns the size to
/// draw it at and, if the user moved it, the pointer position: `None` in it
/// stands for a double click, the request to centre the marker.
fn handle(
    ui: &egui::Ui,
    name: impl egui::AsIdSalt,
    at: Rect,
    vertical: bool,
) -> (f32, Option<Option<Pos2>>) {
    let response = ui
        .interact(at, ui.scope_id().with(name), Sense::click_and_drag())
        .on_hover_and_drag_cursor(if vertical {
            egui::CursorIcon::ResizeVertical
        } else {
            egui::CursorIcon::ResizeHorizontal
        });
    let scale = if response.hovered() || response.dragged() {
        1.5
    } else {
        1.0
    };
    let moved = if response.double_clicked() {
        Some(None)
    } else if response.dragged() {
        response.interact_pointer_pos().map(Some)
    } else {
        None
    };
    (scale, moved)
}

/// Positions the device can take are multiples of a unit.
fn snap(div: f32, limit: f32) -> f32 {
    ((div * UNITS_PER_DIV).round() / UNITS_PER_DIV).clamp(-limit, limit)
}

/// The colour of a trace that is of no device any more: the capture
/// stays on the screen when the device is gone, and is not to look as
/// if it still came in.
pub fn stale(color: Color32) -> Color32 {
    color.gamma_multiply(STALE)
}

/// How much of its colour a trace of no device keeps.
const STALE: f32 = 0.4;

pub fn color_of(channel: usize) -> Color32 {
    if channel == MATH_CHANNEL {
        MATH_COLOR
    } else {
        CHANNEL_COLORS[(channel - 1) % CHANNEL_COLORS.len()]
    }
}

/// The points of a line that goes from left to right, with no more of them
/// than can be told apart where a pixel is `pixel` wide: of all that are in
/// the same pixel across, the highest and the lowest, in the order they
/// come in. The line covers what it covered, to the pixel.
///
/// A screen of ten thousand samples is some ten to the pixel, and egui
/// makes triangles of every piece of the line each time it is drawn: that
/// was as much work as all the rest of drawing the window.
fn thin(points: Vec<Pos2>, pixel: f32) -> Vec<Pos2> {
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return points;
    };
    let columns = ((last.x - first.x) / pixel).abs();
    // Not worth it, or not numbers, or not a pixel size.
    if !(pixel > 0.0 && (points.len() as f32) > 4.0 * columns.max(1.0)) {
        return points;
    }
    let mut thinned = Vec::with_capacity(2 * columns as usize + 4);
    let mut flush = |low: Pos2, high: Pos2, low_first: bool| {
        // Level, or one point alone.
        if low.y == high.y {
            thinned.push(low);
        } else if low_first {
            thinned.extend([low, high]);
        } else {
            thinned.extend([high, low]);
        }
    };
    // The column that is gathered, its lowest and highest point and whether
    // the lowest came first.
    let mut of: Option<(f32, Pos2, Pos2, bool)> = None;
    for point in points {
        let column = (point.x / pixel).floor();
        match &mut of {
            Some((at, low, high, low_first)) if *at == column => {
                if point.y < low.y {
                    *low = point;
                    *low_first = false;
                }
                if point.y > high.y {
                    *high = point;
                    *low_first = true;
                }
            }
            _ => {
                if let Some((_, low, high, low_first)) = of {
                    flush(low, high, low_first);
                }
                of = Some((column, point, point, true));
            }
        }
    }
    if let Some((_, low, high, low_first)) = of {
        flush(low, high, low_first);
    }
    thinned
}

/// Paints the screen. The markers on its edges can be dragged, and double
/// clicked to centre them. The cursors can be dragged, too.
pub fn show(ui: &mut egui::Ui, size: egui::Vec2, info: &ScreenInfo) -> ScreenAction {
    let mut action = ScreenAction::default();
    let (response, painter) = ui.allocate_painter(size, Sense::hover());
    let outer = response.rect;
    painter.rect_filled(outer, 4.0, BACKGROUND);

    // Leave room for the markers on both sides and the captions on top,
    // and for the histogram, past the marker of the trigger level.
    let strip = if info.histogram.is_some() {
        HISTOGRAM_WIDTH + MARKER_ROOM
    } else {
        0.0
    };
    let rect = Rect::from_min_max(
        outer.min + vec2(18.0, 22.0),
        outer.max - vec2(18.0 + strip, 10.0),
    );
    if rect.width() < 50.0 || rect.height() < 50.0 {
        return action;
    }
    // Where the marker of the trigger level takes the mouse, to the right.
    let marker_right = if strip > 0.0 {
        rect.right() + MARKER_ROOM
    } else {
        outer.right()
    };
    let h_divs = info.h_divs.max(1);
    let div_w = rect.width() / h_divs as f32;
    let div_h = rect.height() / V_DIVS;
    let centre = rect.center();
    let y_of = |div: f32| centre.y - div * div_h;
    let v_limit = V_DIVS / 2.0;
    let div_of_y = |y: f32| snap((centre.y - y) / div_h, v_limit);

    // Graticule.
    let grid = Stroke::new(1.0, GRID);
    let axis = Stroke::new(1.0, AXIS);
    for i in 1..h_divs {
        let x = rect.left() + i as f32 * div_w;
        painter.vline(x, rect.y_range(), grid);
    }
    for i in 1..V_DIVS as usize {
        let y = rect.top() + i as f32 * div_h;
        painter.hline(rect.x_range(), y, grid);
    }
    painter.vline(centre.x, rect.y_range(), axis);
    painter.hline(rect.x_range(), centre.y, axis);
    // Five ticks per division on the centre axes.
    for i in 0..=(h_divs * 5) {
        let x = rect.left() + i as f32 * div_w / 5.0;
        painter.vline(x, (centre.y - 3.0)..=(centre.y + 3.0), axis);
    }
    for i in 0..=(V_DIVS as usize * 5) {
        let y = rect.top() + i as f32 * div_h / 5.0;
        painter.hline((centre.x - 3.0)..=(centre.x + 3.0), y, axis);
    }
    painter.rect_stroke(rect, 0.0, axis, StrokeKind::Outside);

    // What the zoom shows: under the traces, and dragged where the
    // cursors are not.
    if let Some([from, to]) = info.zoom {
        let band = Rect::from_x_y_ranges(
            (centre.x + from * div_w).max(rect.left())..=(centre.x + to * div_w).min(rect.right()),
            rect.y_range(),
        );
        let response = ui
            .interact(band, ui.scope_id().with("zoom"), Sense::click_and_drag())
            .on_hover_cursor(egui::CursorIcon::Grab);
        if response.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        if response.double_clicked() {
            action.zoom_centre = Some(0.0);
        } else if response.dragged() {
            action.zoom_centre = Some((from + to) / 2.0 + response.drag_delta().x / div_w);
        }
        painter.rect_filled(band, 0.0, Color32::from_white_alpha(18));
        let edge = Stroke::new(1.0, TEXT.gamma_multiply(0.6));
        painter.vline(band.left(), rect.y_range(), edge);
        painter.vline(band.right(), rect.y_range(), edge);
    }

    // What the marker under the pointer is at: drawn last, over the traces.
    let mut told = None;
    if ui.rect_contains_pointer(outer) {
        action.over = Some(Over::Screen);
    }
    if ui.rect_contains_pointer(rect)
        && let Some(pos) = ui.ctx().pointer_latest_pos()
    {
        action.pointer = Some([(pos.x - centre.x) / div_w, (centre.y - pos.y) / div_h]);
    }

    // Trigger level.
    if let Some(trigger) = &info.trigger {
        let color = color_of(trigger.channel);
        let y = y_of(trigger.div).clamp(rect.top(), rect.bottom());
        let x = rect.right() + 3.0;
        let (scale, moved) = handle(
            ui,
            "trigger level",
            Rect::from_min_max(
                pos2(rect.right(), y - HANDLE_REACH),
                pos2(marker_right, y + HANDLE_REACH),
            ),
            true,
        );
        if let Some(pos) = moved {
            action.trigger_level = Some(pos.map_or(0.0, |pos| div_of_y(pos.y)));
        }
        if scale > 1.0 {
            told = Some((y, true, trigger.told.as_str(), color));
        }

        painter.extend(Shape::dashed_line(
            &[pos2(rect.left(), y), pos2(rect.right(), y)],
            Stroke::new(
                1.0,
                color.gamma_multiply(if moved.is_some() { 0.9 } else { 0.45 }),
            ),
            4.0,
            6.0,
        ));
        painter.add(Shape::convex_polygon(
            vec![
                pos2(x, y),
                pos2(x + 8.0 * scale, y - 5.0 * scale),
                pos2(x + 8.0 * scale, y + 5.0 * scale),
            ],
            color,
            Stroke::NONE,
        ));
        painter.text(
            pos2(x + 9.0, y),
            Align2::LEFT_CENTER,
            "T",
            FontId::proportional(10.0),
            if scale > 1.0 { BACKGROUND } else { color },
        );
    }

    // Trigger point: the zoom need not have it.
    let h_limit = h_divs as f32 / 2.0;
    if let Some(time_div) = info.time_div.filter(|div| div.abs() <= h_limit + 1e-3) {
        let color = info.trigger.as_ref().map_or(TEXT, |t| color_of(t.channel));
        let x = (centre.x + time_div * div_w).clamp(rect.left(), rect.right());
        let (scale, moved) = handle(
            ui,
            "trigger point",
            Rect::from_min_max(
                pos2(x - HANDLE_REACH, rect.top() - 14.0),
                pos2(x + HANDLE_REACH, rect.top()),
            ),
            false,
        );
        if let Some(pos) = moved {
            action.time_div =
                Some(pos.map_or(0.0, |pos| snap((pos.x - centre.x) / div_w, h_limit)));
        }
        if moved.is_some() {
            painter.vline(
                x,
                rect.y_range(),
                Stroke::new(1.0, color.gamma_multiply(0.6)),
            );
        }
        action.trigger_mark = Some(Shape::convex_polygon(
            vec![
                pos2(x, rect.top() - 2.0),
                pos2(x - 5.0 * scale, rect.top() - 2.0 - 8.0 * scale),
                pos2(x + 5.0 * scale, rect.top() - 2.0 - 8.0 * scale),
            ],
            color,
            Stroke::NONE,
        ));
    }

    // Channel zero levels.
    for marker in info.offsets {
        let color = color_of(marker.channel);
        let y = y_of(marker.div).clamp(rect.top(), rect.bottom());
        let x = rect.left() - 3.0;
        let (scale, moved) = handle(
            ui,
            ("channel", marker.channel),
            Rect::from_min_max(
                pos2(outer.left(), y - HANDLE_REACH),
                pos2(rect.left(), y + HANDLE_REACH),
            ),
            true,
        );
        if scale > 1.0 {
            told = Some((y, false, marker.told.as_str(), color));
            action.over = Some(Over::Channel(marker.channel));
        }
        if let Some(pos) = moved {
            action.channel_offset = Some((marker.channel, pos.map_or(0.0, |pos| div_of_y(pos.y))));
            painter.extend(Shape::dashed_line(
                &[pos2(rect.left(), y), pos2(rect.right(), y)],
                Stroke::new(1.0, color.gamma_multiply(0.6)),
                2.0,
                6.0,
            ));
        }
        painter.add(Shape::convex_polygon(
            vec![
                pos2(x, y),
                pos2(x - 8.0 * scale, y - 5.0 * scale),
                pos2(x - 8.0 * scale, y + 5.0 * scale),
            ],
            color,
            Stroke::NONE,
        ));
        painter.text(
            pos2(x - 9.0, y),
            Align2::RIGHT_CENTER,
            marker.channel.to_string(),
            FontId::proportional(10.0),
            if scale > 1.0 { BACKGROUND } else { color },
        );
    }

    // Traces, clipped to the graticule: those of the captures before under
    // the one of the last.
    let trace_painter = painter.with_clip_rect(rect);
    let shade = |color: Color32| if info.stale { stale(color) } else { color };
    if let Some(retained) = info.retained {
        trace_painter.image(
            retained,
            rect,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            shade(Color32::WHITE),
        );
    }
    let last = info.retained.is_none() || !info.retained_alone;
    for trace in info.traces.iter().chain(info.math).filter(|_| last) {
        if trace.divs.len() < 2 {
            continue;
        }
        let color = shade(color_of(trace.channel));
        let on_screen = |[x, y]: [f32; 2]| pos2(rect.left() + x * div_w, y_of(y));
        // The band of Peak detect, behind the trace. A line down every
        // pixel across, from the most to the least of all that is in it
        // and next to it: a spike of one sample among hundreds to the
        // pixel is as wide as any, and cannot fall between two.
        if !trace.band.is_empty() {
            let stroke = Stroke::new(1.0, color.gamma_multiply(0.45));
            let spacing = div_w / trace.per_div;
            let start = rect.left() + trace.start_div * div_w;
            let last = trace.band.len() - 1;
            let from = start.max(rect.left()).floor() as i32;
            let to = (start + last as f32 * spacing).min(rect.right()).ceil() as i32;
            for x in from..to {
                let first = (((x as f32 - start) / spacing).floor().max(0.0) as usize).min(last);
                let end = ((((x + 1) as f32 - start) / spacing).ceil().max(0.0) as usize).min(last);
                let (mut least, mut most) = (f32::INFINITY, f32::NEG_INFINITY);
                for [low, high] in &trace.band[first..=end.max(first)] {
                    least = least.min(*low);
                    most = most.max(*high);
                }
                let x = x as f32 + 0.5;
                trace_painter.line_segment(
                    [pos2(x, y_of(most) - 0.5), pos2(x, y_of(least) + 0.5)],
                    stroke,
                );
            }
        }
        if div_w / trace.per_div >= DOT_SPACING {
            for sample in trace.samples() {
                trace_painter.circle_filled(on_screen(sample), 2.5, color);
            }
        }
        let points = thin(
            trace.line(info.smooth).map(on_screen).collect(),
            1.0 / ui.ctx().pixels_per_point(),
        );
        trace_painter.add(Shape::line(points, Stroke::new(1.5, color)));
    }

    // Where a trace is beyond the top or the bottom, an arrow of its
    // colour at that edge: it is cut there, and nothing else tells. Of
    // the retained ones too, which are of the same scale.
    for trace in info.traces.iter().chain(info.math) {
        let color = shade(color_of(trace.channel));
        let runs = beyond(trace, h_divs as f32);
        for (places, edge, out) in [(&runs[0], rect.top(), -1.0), (&runs[1], rect.bottom(), 1.0)] {
            let mut last = f32::NEG_INFINITY;
            for place in places {
                let x = rect.left() + place * div_w;
                if x - last < ARROW_SPACING {
                    continue;
                }
                last = x;
                let tip = edge - out * 2.0;
                painter.add(Shape::convex_polygon(
                    vec![
                        pos2(x, tip),
                        pos2(x - 5.0, tip - out * 8.0),
                        pos2(x + 5.0, tip - out * 8.0),
                    ],
                    color,
                    Stroke::new(1.0, BACKGROUND),
                ));
            }
        }
    }

    if let Some(histogram) = info.histogram {
        let strip = Rect::from_min_max(
            pos2(marker_right, rect.top()),
            pos2(marker_right + HISTOGRAM_WIDTH, rect.bottom()),
        );
        draw_histogram(&painter, strip, histogram, info.histogram_log, info.stale);
    }

    // Cursors: over the traces, and they can be taken anywhere along them.
    let cursor_stroke = |active: bool| {
        Stroke::new(
            1.0,
            CURSOR_COLOR.gamma_multiply(if active { 1.0 } else { 0.7 }),
        )
    };
    if let Some(cursors) = info.cursors_time {
        let limit = h_limit;
        for (idx, div) in cursors.into_iter().enumerate() {
            // Not on the zoom.
            if div.abs() > limit + 1e-3 {
                continue;
            }
            let x = (centre.x + div * div_w).clamp(rect.left(), rect.right());
            let (scale, moved) = handle(
                ui,
                ("time cursor", idx),
                Rect::from_min_max(
                    pos2(x - CURSOR_REACH, rect.top()),
                    pos2(x + CURSOR_REACH, rect.bottom()),
                ),
                false,
            );
            if let Some(Some(pos)) = moved {
                action.cursor_time = Some((idx, ((pos.x - centre.x) / div_w).clamp(-limit, limit)));
            }
            painter.extend(Shape::dashed_line(
                &[pos2(x, rect.top()), pos2(x, rect.bottom())],
                cursor_stroke(scale > 1.0),
                6.0,
                3.0,
            ));
            painter.text(
                pos2(x + 3.0, rect.bottom() - 2.0),
                Align2::LEFT_BOTTOM,
                format!("X{}", idx + 1),
                FontId::proportional(10.0),
                CURSOR_COLOR,
            );
        }
    }
    if let Some(cursors) = info.cursors_level {
        for (idx, div) in cursors.into_iter().enumerate() {
            let y = y_of(div).clamp(rect.top(), rect.bottom());
            let (scale, moved) = handle(
                ui,
                ("level cursor", idx),
                Rect::from_min_max(
                    pos2(rect.left(), y - CURSOR_REACH),
                    pos2(rect.right(), y + CURSOR_REACH),
                ),
                true,
            );
            if let Some(Some(pos)) = moved {
                action.cursor_level =
                    Some((idx, ((centre.y - pos.y) / div_h).clamp(-v_limit, v_limit)));
            }
            painter.extend(Shape::dashed_line(
                &[pos2(rect.left(), y), pos2(rect.right(), y)],
                cursor_stroke(scale > 1.0),
                6.0,
                3.0,
            ));
            painter.text(
                pos2(rect.right() - 3.0, y - 1.0),
                Align2::RIGHT_BOTTOM,
                format!("Y{}", idx + 1),
                FontId::proportional(10.0),
                CURSOR_COLOR,
            );
        }
    }

    if let Some((y, right, text, color)) = told {
        tell(&painter, rect, y, right, text, color);
    }

    painter.text(
        pos2(rect.left(), outer.top() + 5.0),
        Align2::LEFT_TOP,
        info.caption,
        FontId::proportional(12.0),
        TEXT,
    );
    // At the right of the whole screen, the strip of the histogram too:
    // the rate is told left of it, as far from that edge.
    painter.text(
        pos2(outer.right() - 18.0, outer.top() + 5.0),
        Align2::RIGHT_TOP,
        info.state,
        FontId::proportional(12.0),
        info.state_color,
    );

    action
}

/// A line of a [`Graph`]: its points are in divisions from the left and
/// from the bottom edge.
pub struct GraphLine {
    pub color: Color32,
    pub points: Vec<[f32; 2]>,
}

/// What [`show_graph`] paints: something that is not volts over time.
pub struct Graph<'a> {
    pub h_divs: usize,
    pub v_divs: usize,
    /// Make the divisions as wide as high, as the scales of both axes are
    /// of a kind.
    pub square: bool,
    /// Draw the axes through the centre.
    pub axes: bool,
    pub lines: &'a [GraphLine],
    /// A point to mark, as those of the lines.
    pub mark: Option<[f32; 2]>,
    /// What the mark is, in the top right corner inside the grid.
    pub mark_label: Option<&'a str>,
    /// Labels below the bottom edge, at divisions from the left.
    pub x_labels: &'a [(f32, String)],
    /// Where the lines across are, in divisions from the left, if not at
    /// each division.
    pub x_lines: Option<&'a [f32]>,
    /// Labels left of the left edge, at divisions from the bottom.
    pub y_labels: &'a [(f32, String)],
    /// Text in the middle, if there is nothing to draw.
    pub message: Option<&'a str>,
    /// Text in the top left corner.
    pub caption: &'a str,
    /// Text in the top right corner.
    pub state: &'a str,
    pub state_color: Color32,
    /// The levels on the left can be dragged.
    pub levels_movable: bool,
    /// Markers across, in divisions from the left, and where each reads
    /// the line, if it does.
    pub markers: Option<[f32; 2]>,
    pub marked: [Option<[f32; 2]>; 2],
    /// Cursors of levels, in divisions from the bottom.
    pub cursors_level: Option<[f32; 2]>,
}

/// What the user moved on a graph.
#[derive(Default)]
pub struct GraphAction {
    /// While the levels on the left are dragged, by how many divisions up
    /// since that began; `None` in it for a double click.
    pub levels: Option<Option<f32>>,
    /// Which of the markers and where it was dragged to, in divisions from
    /// the left.
    pub marker: Option<(usize, f32)>,
    /// Which of the cursors of levels and where, from the bottom.
    pub cursor_level: Option<(usize, f32)>,
    /// Whether the pointer is over the graph, for the wheel.
    pub over: bool,
    /// Where on the graph the pointer is, in divisions from the left and
    /// from the bottom.
    pub pointer: Option<[f32; 2]>,
}

pub fn show_graph(ui: &mut egui::Ui, size: egui::Vec2, info: &Graph) -> GraphAction {
    let mut action = GraphAction::default();
    let (response, painter) = ui.allocate_painter(size, Sense::hover());
    let outer = response.rect;
    painter.rect_filled(outer, 4.0, BACKGROUND);
    action.over = ui.rect_contains_pointer(outer);

    // Room for the captions on top and for the labels left and below.
    let room = Rect::from_min_max(outer.min + vec2(52.0, 22.0), outer.max - vec2(18.0, 22.0));
    let (h_divs, v_divs) = (info.h_divs.max(1) as f32, info.v_divs.max(1) as f32);
    if room.width() < 50.0 || room.height() < 50.0 {
        return action;
    }
    let mut div = vec2(room.width() / h_divs, room.height() / v_divs);
    if info.square {
        div = egui::Vec2::splat(div.x.min(div.y));
    }
    let rect = Rect::from_center_size(room.center(), vec2(div.x * h_divs, div.y * v_divs));
    let at = |[x, y]: [f32; 2]| pos2(rect.left() + x * div.x, rect.bottom() - y * div.y);
    if ui.rect_contains_pointer(rect)
        && let Some(pos) = ui.ctx().pointer_latest_pos()
    {
        action.pointer = Some([
            (pos.x - rect.left()) / div.x,
            (rect.bottom() - pos.y) / div.y,
        ]);
    }

    let grid = Stroke::new(1.0, GRID);
    let axis = Stroke::new(1.0, AXIS);
    match info.x_lines {
        Some(lines) => {
            for x in lines {
                painter.vline(rect.left() + x * div.x, rect.y_range(), grid);
            }
        }
        None => {
            for i in 1..info.h_divs {
                painter.vline(rect.left() + i as f32 * div.x, rect.y_range(), grid);
            }
        }
    }
    for i in 1..info.v_divs {
        painter.hline(rect.x_range(), rect.top() + i as f32 * div.y, grid);
    }
    if info.axes {
        painter.vline(rect.center().x, rect.y_range(), axis);
        painter.hline(rect.x_range(), rect.center().y, axis);
    }
    painter.rect_stroke(rect, 0.0, axis, StrokeKind::Outside);

    let small = FontId::proportional(11.0);
    for (x, label) in info.x_labels {
        let align = if *x <= 0.0 {
            Align2::LEFT_TOP
        } else if *x >= h_divs {
            Align2::RIGHT_TOP
        } else {
            Align2::CENTER_TOP
        };
        let pos = at([*x, 0.0]) + vec2(0.0, 4.0);
        painter.text(pos, align, label, small.clone(), TEXT);
    }
    let mut levels_color = TEXT;
    if info.levels_movable {
        let strip = Rect::from_x_y_ranges(outer.left()..=rect.left(), rect.y_range());
        let response = ui
            .interact(strip, ui.scope_id().with("levels"), Sense::click_and_drag())
            .on_hover_and_drag_cursor(egui::CursorIcon::ResizeVertical);
        if response.double_clicked() {
            action.levels = Some(None);
        } else if response.dragged()
            && let (Some(from), Some(to)) = (
                ui.input(|input| input.pointer.press_origin()),
                response.interact_pointer_pos(),
            )
        {
            action.levels = Some(Some((from.y - to.y) / div.y));
        }
        if response.hovered() || response.dragged() {
            levels_color = CURSOR_COLOR;
        }
    }
    for (y, label) in info.y_labels {
        let pos = at([0.0, *y]) - vec2(6.0, 0.0);
        painter.text(
            pos,
            Align2::RIGHT_CENTER,
            label,
            small.clone(),
            levels_color,
        );
    }

    let clipped = painter.with_clip_rect(rect);
    for line in info.lines {
        if line.points.len() < 2 {
            continue;
        }
        let points: Vec<Pos2> = line.points.iter().map(|&point| at(point)).collect();
        clipped.add(Shape::line(points, Stroke::new(1.5, line.color)));
    }
    if let Some(mark) = info.mark {
        clipped.circle_stroke(at(mark), 5.0, Stroke::new(1.5, CURSOR_COLOR));
    }
    // Markers and cursors, over the lines, as those of the screen.
    let cursor_stroke = |active: bool| {
        Stroke::new(
            1.0,
            CURSOR_COLOR.gamma_multiply(if active { 1.0 } else { 0.7 }),
        )
    };
    if let Some(markers) = info.markers {
        for (idx, place) in markers.into_iter().enumerate() {
            let x = at([place.clamp(0.0, h_divs), 0.0]).x;
            let (scale, moved) = handle(
                ui,
                ("marker", idx),
                Rect::from_min_max(
                    pos2(x - CURSOR_REACH, rect.top()),
                    pos2(x + CURSOR_REACH, rect.bottom()),
                ),
                false,
            );
            if let Some(Some(pos)) = moved {
                action.marker = Some((idx, ((pos.x - rect.left()) / div.x).clamp(0.0, h_divs)));
            }
            painter.extend(Shape::dashed_line(
                &[pos2(x, rect.top()), pos2(x, rect.bottom())],
                cursor_stroke(scale > 1.0),
                6.0,
                3.0,
            ));
            painter.text(
                pos2(x + 3.0, rect.bottom() - 2.0),
                Align2::LEFT_BOTTOM,
                format!("M{}", idx + 1),
                FontId::proportional(10.0),
                CURSOR_COLOR,
            );
            if let Some(point) = info.marked[idx] {
                clipped.circle_filled(at(point), 3.5, CURSOR_COLOR);
            }
        }
    }
    if let Some(cursors) = info.cursors_level {
        for (idx, place) in cursors.into_iter().enumerate() {
            let y = at([0.0, place.clamp(0.0, v_divs)]).y;
            let (scale, moved) = handle(
                ui,
                ("level cursor", idx),
                Rect::from_min_max(
                    pos2(rect.left(), y - CURSOR_REACH),
                    pos2(rect.right(), y + CURSOR_REACH),
                ),
                true,
            );
            if let Some(Some(pos)) = moved {
                action.cursor_level =
                    Some((idx, ((rect.bottom() - pos.y) / div.y).clamp(0.0, v_divs)));
            }
            painter.extend(Shape::dashed_line(
                &[pos2(rect.left(), y), pos2(rect.right(), y)],
                cursor_stroke(scale > 1.0),
                6.0,
                3.0,
            ));
            painter.text(
                pos2(rect.right() - 3.0, y - 1.0),
                Align2::RIGHT_BOTTOM,
                format!("Y{}", idx + 1),
                FontId::proportional(10.0),
                CURSOR_COLOR,
            );
        }
    }

    if let Some(label) = info.mark_label {
        // On the background: the lines may pass under it.
        let galley =
            painter.layout_no_wrap(label.to_owned(), FontId::proportional(12.0), CURSOR_COLOR);
        let text = Rect::from_min_size(
            pos2(rect.right() - 6.0 - galley.size().x, rect.top() + 6.0),
            galley.size(),
        );
        painter.rect_filled(text.expand(3.0), 2.0, BACKGROUND);
        painter.galley(text.min, galley, CURSOR_COLOR);
    }
    if let Some(message) = info.message {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            message,
            FontId::proportional(13.0),
            TEXT,
        );
    }

    // Over the room, not over the graph: a square one is narrower, and the
    // rate is told left of the state at the right end of the room.
    painter.text(
        pos2(room.left(), outer.top() + 5.0),
        Align2::LEFT_TOP,
        info.caption,
        FontId::proportional(12.0),
        TEXT,
    );
    painter.text(
        pos2(room.right(), outer.top() + 5.0),
        Align2::RIGHT_TOP,
        info.state,
        FontId::proportional(12.0),
        info.state_color,
    );
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::TimeScale;
    use rusty6022_lib::Scale;

    fn frame(channels: &[usize], samples: usize, time_scale: TimeScale) -> (Frame, Settings) {
        let mut settings = Settings {
            time_scale,
            ..Settings::default()
        };
        for (idx, channel) in settings.channels.iter_mut().enumerate() {
            channel.enabled = channels.contains(&(idx + 1));
        }
        let frame = Frame {
            channels: channels
                .iter()
                .map(|&channel| (channel, (0..samples).map(|i| (i % 7) as f32).collect()))
                .collect(),
            config: settings.config(),
            trigger_at: samples as f32 / 2.0,
            extremes: Vec::new(),
            triggered: true,
            clipped: [false; 2],
            signals: None,
        };
        (frame, settings)
    }

    #[test]
    fn decode_block() {
        // 1 ms per division is 1000 samples to it: the screen is the
        // 10000 around the trigger point, and one more for its right edge.
        let (frame, mut settings) = frame(&[1, 2], 20_000, TimeScale::MS1);
        let traces = decode(&frame, &settings);
        assert_eq!(traces.len(), 2);
        assert_eq!(traces[1].channel, 2);
        assert_eq!(traces[1].per_div, 1000.0);
        assert_eq!(traces[1].divs.len(), 10_001);
        assert_eq!(traces[1].whole.len(), 20_000);
        assert_eq!(traces[1].start_div, 0.0);
        assert_eq!(traces[1].divs[0], (5000 % 7) as f32);
        assert!(traces[1].curve.is_empty());

        // The trigger point two divisions left of the centre: the screen
        // begins 3000 samples before it.
        settings.time_offset_div = -2.0;
        let trace = &decode(&frame, &settings)[0];
        assert_eq!(trace.divs[0], (7000 % 7) as f32);
        assert_eq!(trace.start_div, 0.0);

        // Scale and position are made here.
        settings.channels[0].scale = Scale::V2;
        settings.channels[0].offset_div = 1.0;
        let trace = &decode(&frame, &settings)[0];
        assert_eq!(trace.divs[1], 1.5);
    }

    #[test]
    fn decode_part_of_a_sample() {
        // The trigger point a quarter of a sample after one: the samples
        // are as much to the left of where they would be.
        let (mut frame, settings) = frame(&[1], 20_000, TimeScale::MS1);
        frame.trigger_at = 10_000.25;
        let trace = &decode(&frame, &settings)[0];
        assert_eq!(trace.divs[0], (5000 % 7) as f32);
        assert!((trace.start_div + 0.25 / 1000.0).abs() < 1e-6);
    }

    #[test]
    fn decode_fast() {
        // 100 ns per division at 30 MS/s: three samples to the division,
        // and a curve of 34 points from one to the next.
        let fastest = TimeScale::all().next().unwrap();
        let (frame, settings) = frame(&[1], 20_000, fastest);
        let trace = &decode(&frame, &settings)[0];
        assert_eq!(trace.per_div, 3.0);
        assert_eq!(trace.divs.len(), 31);
        assert_eq!(trace.start_div, 0.0);
        assert_eq!(trace.curve_step, 34);
        assert_eq!(trace.curve.len(), 30 * 34 + 1);
        for (idx, &sample) in trace.divs.iter().enumerate() {
            assert_eq!(trace.curve[idx * 34], sample);
        }
    }

    #[test]
    fn decode_roll() {
        // 1 s per division is 1000 samples to it. What there is ends at
        // the right edge: 2501 samples begin seven and a half divisions in.
        let slow = TimeScale::at_least(1.0);
        let (frame, settings) = frame(&[1], 2501, slow);
        assert!(frame.config.roll);
        let trace = &decode(&frame, &settings)[0];
        assert_eq!(trace.divs.len(), 2501);
        assert_eq!(trace.start_div, 7.5);

        // A screen and one more: the first is on the left edge.
        let (frame, settings) = frame_of(10_001, slow);
        let trace = &decode(&frame, &settings)[0];
        assert_eq!(trace.divs.len(), 10_001);
        assert_eq!(trace.start_div, 0.0);
    }

    #[test]
    fn decode_zoomed() {
        // 100 µs per division of 1 ms: 100 samples to it, the screen is the
        // 1000 around its centre, and one more.
        let (frame, mut settings) = frame(&[1, 2], 20_000, TimeScale::MS1);
        let fast = TimeScale::at_least(100e-6);
        let mut zoom = Zoom {
            time_scale: fast,
            centre_div: 0.0,
        };
        assert_eq!(zoom.half_width(settings.time_scale), 0.5);
        let traces = decode_zoom(&frame, &settings, Some(zoom));
        assert_eq!(traces.len(), 2);
        assert_eq!(traces[0].per_div, 100.0);
        assert_eq!(traces[0].divs.len(), 1001);
        assert_eq!(traces[0].divs[0], (9500 % 7) as f32);
        assert_eq!(traces[0].start_div, 0.0);
        assert_eq!(traces[0].whole.len(), 20_000);

        // Two divisions right of the centre of the screen, which has the
        // trigger point a division left of its own.
        zoom.centre_div = 2.0;
        settings.time_offset_div = -1.0;
        let trace = &decode_zoom(&frame, &settings, Some(zoom))[0];
        assert_eq!(trace.divs[0], (12_500 % 7) as f32);

        // Rolling: of the screen that ends with the last sample.
        let slow = TimeScale::at_least(1.0);
        let (frame, settings) = frame_of(10_001, slow);
        let zoom = Zoom {
            time_scale: TimeScale::at_least(0.1),
            centre_div: -4.5,
        };
        let trace = &decode_zoom(&frame, &settings, Some(zoom))[0];
        assert_eq!(trace.per_div, 100.0);
        assert_eq!(trace.divs.len(), 1001);
        assert_eq!(trace.divs[0], 0.0);
    }

    fn frame_of(samples: usize, time_scale: TimeScale) -> (Frame, Settings) {
        frame(&[1], samples, time_scale)
    }

    #[test]
    fn decode_band() {
        // The band of Peak detect is of the samples on the screen, at the
        // scale and the position of the channel, and the least and the
        // most are of it.
        let (mut frame, mut settings) = frame(&[1, 2], 20_000, TimeScale::MS1);
        let least: Vec<f32> = (0..20_000).map(|i| -((i % 5) as f32)).collect();
        let most: Vec<f32> = (0..20_000).map(|i| 7.0 + (i % 3) as f32).collect();
        frame.extremes = vec![(2, [least, most])];
        settings.channels[1].offset_div = 1.0;
        let traces = decode(&frame, &settings);
        assert!(traces[0].band.is_empty());
        assert_eq!(traces[0].min_max_mean().unwrap().1, 6.0);
        assert_eq!(traces[0].middle(), Some(3.0));
        let trace = &traces[1];
        assert_eq!(trace.band.len(), trace.divs.len());
        // The first on the screen is sample 5000 of the block, and 1 V is
        // a division.
        assert_eq!(trace.band[0], [1.0, 10.0]);
        let (min, max, mean) = trace.min_max_mean().unwrap();
        assert_eq!((min, max), (-3.0, 10.0));
        assert!((mean - 4.0).abs() < 0.01, "{mean}");
        // The middle is of the samples, where the trigger is found: not
        // of the band, whose middle is at 3.5.
        assert_eq!(trace.middle(), Some(4.0));
    }

    #[test]
    fn decode_nothing() {
        let (frame, settings) = frame(&[1], 0, TimeScale::MS1);
        let trace = &decode(&frame, &settings)[0];
        assert!(trace.divs.is_empty());
        assert!(trace.curve.is_empty());
    }

    #[test]
    fn beyond_the_edges() {
        // Ten samples to the division: above the top from 1.0 to 1.2 and
        // at the right end, below the bottom at 3.0, and on the top edge,
        // which is not beyond, at 5.0.
        let mut divs = vec![0.0; 101];
        divs[10..=12].fill(4.5);
        divs[30] = -6.0;
        divs[50] = 4.0;
        divs[99..].fill(5.0);
        let mut trace = Trace {
            channel: 1,
            divs,
            per_div: 10.0,
            start_div: 0.0,
            curve: Vec::new(),
            curve_step: 0,
            whole: Vec::new(),
            band: Vec::new(),
        };
        let [above, below] = beyond(&trace, 10.0);
        assert_eq!(above.len(), 2);
        assert!((above[0] - 1.1).abs() < 1e-5);
        assert!((above[1] - 9.95).abs() < 1e-5);
        assert_eq!(below, [3.0]);

        // The band of Peak detect counts, where its mean is on the screen.
        trace.band = vec![[0.0, 0.0]; 101];
        trace.band[70] = [-4.2, 0.5];
        let [above, below] = beyond(&trace, 10.0);
        assert_eq!(above.len(), 2);
        assert_eq!(below, [3.0, 7.0]);

        // Nothing of a trace that is on the screen.
        trace.divs = vec![3.9; 101];
        trace.band.clear();
        assert_eq!(beyond(&trace, 10.0), [Vec::<f32>::new(), Vec::new()]);
    }

    #[test]
    fn thins() {
        // A hundred points to the pixel, a triangle wave: of each pixel
        // its two extremes are left, in the order they came in.
        let wave = |i: usize| ((i % 50) as f32 - 25.0).abs();
        let points: Vec<Pos2> = (0..1000)
            .map(|i| pos2(10.0 + i as f32 * 0.01, wave(i)))
            .collect();
        let thinned = thin(points.clone(), 1.0);
        assert_eq!(thinned.len(), 20);
        for pair in thinned.chunks(2) {
            assert_eq!(pair[0].y, 25.0);
            assert_eq!(pair[1].y, 0.0);
            assert!(pair[0].x < pair[1].x);
        }
        // The first point of each pixel is its highest, the 26th its
        // lowest.
        assert_eq!(thinned[0], points[0]);
        assert_eq!(thinned[1], points[25]);
        assert_eq!(thinned[2], points[100]);

        // Half as wide pixels, twice the points.
        assert_eq!(thin(points.clone(), 0.5).len(), 40);
        // A flat line is one point to the pixel.
        let flat: Vec<Pos2> = (0..1000).map(|i| pos2(i as f32 * 0.01, 3.0)).collect();
        assert_eq!(thin(flat, 1.0).len(), 10);

        // Few points to the pixel are left as they are, and so is what
        // there is no thinning of.
        let few: Vec<Pos2> = (0..30).map(|i| pos2(i as f32 * 0.3, wave(i))).collect();
        assert_eq!(thin(few.clone(), 1.0), few);
        assert_eq!(thin(points.clone(), 0.0), points);
        assert_eq!(thin(points.clone(), f32::NAN), points);
        assert!(thin(Vec::new(), 1.0).is_empty());
        let odd = vec![pos2(f32::NAN, 0.0); 100];
        assert_eq!(thin(odd, 1.0).len(), 100);
    }

    #[test]
    fn interpolate_sine() {
        // 50 MHz sampled every 4 ns: five samples a period.
        let sine = |at: f32| (at * std::f32::consts::TAU / 5.0).sin();
        let samples: Vec<f32> = (0..200).map(|i| sine(i as f32)).collect();
        let curve = interpolate(&samples, 90, 20, 10);
        assert_eq!(curve.len(), 191);
        for (idx, &value) in curve.iter().enumerate() {
            let expected = sine(90.0 + idx as f32 / 10.0);
            assert!((value - expected).abs() < 0.01, "{idx}: {value} {expected}");
        }
    }

    #[test]
    fn interpolate_flat() {
        // Up to the ends of the data, where samples are missing.
        let curve = interpolate(&[1.5; 12], 0, 12, 4);
        assert_eq!(curve.len(), 45);
        assert!(curve.iter().all(|value| (value - 1.5).abs() < 1e-5));
        assert!(interpolate(&[1.5; 12], 6, 7, 4).is_empty());
    }
}
