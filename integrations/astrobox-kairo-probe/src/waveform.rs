use std::collections::VecDeque;
use std::f64::consts::PI;
use std::fmt::Write as _;

pub const PPG_RECORD_BYTES: usize = 40;
pub const PPG_HISTORY_CAPACITY: usize = 1_200;
pub const PPG_WINDOW_SECONDS: f64 = 8.0;

const FILTER_LOW_HZ: f64 = 0.5;
const FILTER_HIGH_HZ: f64 = 8.0;
const MAX_PLOT_POINTS: usize = 900;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PpgSample {
    pub timestamp_us: u64,
    pub adc: [u32; 4],
    pub gain: [u16; 4],
}

#[derive(Clone, Debug, Default)]
pub struct PpgBuffer {
    pub samples: VecDeque<PpgSample>,
    pub revision: u64,
}

impl PpgBuffer {
    pub fn push(&mut self, sample: PpgSample) {
        if self.samples.len() >= PPG_HISTORY_CAPACITY {
            self.samples.pop_front();
        }
        self.samples.push_back(sample);
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn clear(&mut self) {
        if !self.samples.is_empty() {
            self.samples.clear();
            self.revision = self.revision.wrapping_add(1);
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Waveform {
    pub relative_seconds: Vec<f64>,
    pub raw: Vec<f64>,
    pub filtered: Vec<f64>,
    pub sample_rate_hz: f64,
    pub window_samples: usize,
}

impl Waveform {
    pub fn span_seconds(&self) -> f64 {
        match (self.relative_seconds.first(), self.relative_seconds.last()) {
            (Some(first), Some(last)) if last > first => last - first,
            _ => 0.0,
        }
    }

    pub fn normalized(&self) -> (Vec<f64>, Vec<f64>) {
        (
            normalize_centered(&self.raw),
            normalize_centered(&self.filtered),
        )
    }
}

pub fn append_ppg_payload(buffer: &mut PpgBuffer, payload: &[u8]) -> usize {
    if payload.len() < PPG_RECORD_BYTES || payload.len() % PPG_RECORD_BYTES != 0 {
        return 0;
    }
    let mut appended = 0usize;
    for record in payload.chunks_exact(PPG_RECORD_BYTES) {
        let mut ts_bytes = [0u8; 8];
        ts_bytes.copy_from_slice(&record[0..8]);
        let timestamp_us = u64::from_le_bytes(ts_bytes);
        let mut adc = [0u32; 4];
        let mut gain = [0u16; 4];
        for index in 0..4 {
            adc[index] = read_u32(record, 8 + index * 4);
            gain[index] = read_u16(record, 28 + index * 2);
        }
        buffer.push(PpgSample {
            timestamp_us,
            adc,
            gain,
        });
        appended += 1;
    }
    appended
}

fn read_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

pub fn build_waveform(buffer: &PpgBuffer, channel: usize, window_seconds: f64) -> Waveform {
    if buffer.samples.is_empty() {
        return Waveform::default();
    }
    let channel = channel.min(3);
    let samples: Vec<f64> = buffer
        .samples
        .iter()
        .map(|sample| {
            let gain = f64::from(sample.gain[channel].max(1));
            f64::from(sample.adc[channel]) / gain
        })
        .collect();
    let sample_rate_hz = estimate_sample_rate_hz(&buffer.samples);
    let filtered = bandpass_filter(&samples, sample_rate_hz);
    let timestamps: Vec<u64> = buffer
        .samples
        .iter()
        .map(|sample| sample.timestamp_us)
        .collect();
    let span_us = timestamps
        .last()
        .copied()
        .unwrap_or(0)
        .saturating_sub(timestamps.first().copied().unwrap_or(0));
    let use_timestamps = span_us > 0 && timestamps.windows(2).all(|pair| pair[1] >= pair[0]);
    let last_timestamp = timestamps.last().copied().unwrap_or(0);
    let fallback_rate = if sample_rate_hz > 0.0 {
        sample_rate_hz
    } else {
        100.0
    };
    let relative_seconds: Vec<f64> = timestamps
        .iter()
        .enumerate()
        .map(|(index, timestamp)| {
            if use_timestamps {
                (*timestamp as i128 - last_timestamp as i128) as f64 / 1_000_000.0
            } else {
                -((timestamps.len() - 1 - index) as f64) / fallback_rate
            }
        })
        .collect();
    let window_seconds = window_seconds.max(0.1);
    let start = relative_seconds
        .iter()
        .position(|value| *value >= -window_seconds - 1e-9)
        .unwrap_or(0);
    Waveform {
        relative_seconds: relative_seconds[start..].to_vec(),
        raw: samples[start..].to_vec(),
        filtered: filtered[start..].to_vec(),
        sample_rate_hz,
        window_samples: samples.len() - start,
    }
}

fn estimate_sample_rate_hz(samples: &VecDeque<PpgSample>) -> f64 {
    if samples.len() < 2 {
        return 0.0;
    }
    let start = samples.len().saturating_sub(257);
    let mut deltas = Vec::new();
    let mut previous: Option<u64> = None;
    for sample in samples.range(start..) {
        if let Some(previous) = previous {
            let delta = sample.timestamp_us.saturating_sub(previous);
            if delta > 0 {
                deltas.push(delta);
            }
        }
        previous = Some(sample.timestamp_us);
    }
    if deltas.is_empty() {
        return 0.0;
    }
    deltas.sort_unstable();
    let median = deltas[deltas.len() / 2] as f64;
    let rate = 1_000_000.0 / median;
    if rate.is_finite() {
        rate.clamp(1.0, 1_000.0)
    } else {
        0.0
    }
}

pub fn bandpass_filter(samples: &[f64], sample_rate_hz: f64) -> Vec<f64> {
    if samples.is_empty() {
        return Vec::new();
    }
    let mean = samples.iter().sum::<f64>() / samples.len() as f64;
    let centered: Vec<f64> = samples.iter().map(|value| value - mean).collect();
    if !sample_rate_hz.is_finite() || sample_rate_hz < 2.0 {
        return centered;
    }
    let high_cutoff = FILTER_HIGH_HZ.min(sample_rate_hz * 0.45);
    if FILTER_LOW_HZ >= high_cutoff {
        return centered;
    }
    let mut output = centered;
    for q in [0.541_196_10, 1.306_562_96] {
        output = Biquad::highpass(sample_rate_hz, FILTER_LOW_HZ, q).process(&output);
    }
    for q in [0.541_196_10, 1.306_562_96] {
        output = Biquad::lowpass(sample_rate_hz, high_cutoff, q).process(&output);
    }
    output
}

#[derive(Clone, Copy)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

impl Biquad {
    fn highpass(sample_rate_hz: f64, cutoff_hz: f64, q: f64) -> Self {
        let omega = 2.0 * PI * cutoff_hz / sample_rate_hz;
        let cos_omega = omega.cos();
        let alpha = omega.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        Self {
            b0: ((1.0 + cos_omega) * 0.5) / a0,
            b1: (-(1.0 + cos_omega)) / a0,
            b2: ((1.0 + cos_omega) * 0.5) / a0,
            a1: (-2.0 * cos_omega) / a0,
            a2: (1.0 - alpha) / a0,
        }
    }

    fn lowpass(sample_rate_hz: f64, cutoff_hz: f64, q: f64) -> Self {
        let omega = 2.0 * PI * cutoff_hz / sample_rate_hz;
        let cos_omega = omega.cos();
        let alpha = omega.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        Self {
            b0: ((1.0 - cos_omega) * 0.5) / a0,
            b1: (1.0 - cos_omega) / a0,
            b2: ((1.0 - cos_omega) * 0.5) / a0,
            a1: (-2.0 * cos_omega) / a0,
            a2: (1.0 - alpha) / a0,
        }
    }

    fn process(&self, input: &[f64]) -> Vec<f64> {
        let mut z1 = 0.0;
        let mut z2 = 0.0;
        input
            .iter()
            .map(|&x| {
                let y = self.b0 * x + z1;
                z1 = self.b1 * x - self.a1 * y + z2;
                z2 = self.b2 * x - self.a2 * y;
                y
            })
            .collect()
    }
}

fn normalize_centered(values: &[f64]) -> Vec<f64> {
    if values.is_empty() {
        return Vec::new();
    }
    let centered = subtract_mean(values);
    let scale = centered
        .iter()
        .filter(|value| value.is_finite())
        .map(|value| value.abs())
        .fold(0.0_f64, f64::max);
    let scale = if scale > 1e-9 { scale } else { 1.0 };
    centered
        .iter()
        .map(|value| {
            if value.is_finite() {
                value / scale
            } else {
                0.0
            }
        })
        .collect()
}

fn subtract_mean(values: &[f64]) -> Vec<f64> {
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    values.iter().map(|value| value - mean).collect()
}

pub fn build_waveform_svg(
    trace: &Waveform,
    topic: &str,
    channel: usize,
    filtered_mode: bool,
) -> String {
    let width = 760.0;
    let height = 200.0;
    let left = 16.0;
    let right = 14.0;
    let top = 28.0;
    let bottom = 34.0;
    let plot_width = width - left - right;
    let plot_height = height - top - bottom;
    let plot_bottom = top + plot_height;
    let span = if trace.raw.is_empty() {
        PPG_WINDOW_SECONDS
    } else {
        trace.span_seconds().clamp(0.1, PPG_WINDOW_SECONDS)
    };
    let step = time_step_for_span(span);
    let mut svg = String::with_capacity(16_384);
    let _ = writeln!(
        svg,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 760 200\" \
         style=\"display:block;width:100%;height:auto\" role=\"img\" \
         aria-label=\"PPG waveform\">"
    );
    let _ = writeln!(
        svg,
        "<rect x=\"0\" y=\"0\" width=\"760\" height=\"200\" rx=\"8\" \
         fill=\"#111111\" stroke=\"#262626\" stroke-width=\"1\"/>"
    );

    if filtered_mode {
        let _ = writeln!(
            svg,
            "<line x1=\"56\" y1=\"15\" x2=\"76\" y2=\"15\" stroke=\"#6E6E6E\" \
             stroke-width=\"1.1\" opacity=\"0.65\"/>"
        );
        let _ = writeln!(
            svg,
            "<text x=\"81\" y=\"19\" fill=\"#8A8A8A\" font-size=\"10\">原始</text>"
        );
        let _ = writeln!(
            svg,
            "<line x1=\"132\" y1=\"15\" x2=\"152\" y2=\"15\" stroke=\"#E8E8E8\" \
             stroke-width=\"1.8\"/>"
        );
        let _ = writeln!(
            svg,
            "<text x=\"157\" y=\"19\" fill=\"#B8B8B8\" font-size=\"10\">\
             带通 0.5–8 Hz</text>"
        );
        let _ = writeln!(
            svg,
            "<text x=\"255\" y=\"19\" fill=\"#6E6E6E\" font-size=\"9\">\
             极性 ×−1</text>"
        );
    } else {
        let _ = writeln!(
            svg,
            "<line x1=\"56\" y1=\"15\" x2=\"76\" y2=\"15\" stroke=\"#E8E8E8\" \
             stroke-width=\"1.8\"/>"
        );
        let _ = writeln!(
            svg,
            "<text x=\"81\" y=\"19\" fill=\"#B8B8B8\" font-size=\"10\">原始 ADC</text>"
        );
    }

    for fraction in [0.0_f64, 0.5, 1.0] {
        let y = top + plot_height * fraction;
        let stroke = if (fraction - 0.5).abs() < f64::EPSILON {
            "#363636"
        } else {
            "#242424"
        };
        let _ = writeln!(
            svg,
            "<line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" \
             stroke=\"{}\" stroke-width=\"1\"/>",
            left,
            y,
            width - right,
            y,
            stroke
        );
    }

    let mut ticks = Vec::new();
    let mut offset = 0.0;
    while offset < span - step * 0.25 {
        ticks.push(offset);
        offset += step;
    }
    ticks.push(span);
    for offset in ticks {
        let x = left + plot_width * (offset / span);
        let relative = -span + offset;
        let _ = writeln!(
            svg,
            "<line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" \
             stroke=\"#222222\" stroke-width=\"1\" opacity=\"0.8\"/>",
            x, top, x, plot_bottom
        );
        let _ = writeln!(
            svg,
            "<text x=\"{:.1}\" y=\"188\" text-anchor=\"middle\" \
             fill=\"#858585\" font-size=\"9\">{}</text>",
            x,
            format_time_label(relative, step)
        );
    }

    if trace.raw.is_empty() {
        let label = format!("等待 {} · Ch{} 数据…", escape_xml(topic), channel);
        let _ = writeln!(
            svg,
            "<text x=\"380\" y=\"100\" text-anchor=\"middle\" fill=\"#8A8A8A\" \
             font-size=\"12\">{}</text>",
            label
        );
    } else {
        let (raw_points, filtered_points) = trace.normalized();
        let raw_points = display_polarity(&raw_points, filtered_mode);
        let filtered_points = display_polarity(&filtered_points, filtered_mode);
        let raw_polyline = build_polyline(
            &trace.relative_seconds,
            &raw_points,
            left,
            top,
            plot_width,
            plot_height,
            span,
        );
        if filtered_mode {
            let _ = writeln!(
                svg,
                "<polyline fill=\"none\" stroke=\"#6E6E6E\" stroke-width=\"1\" \
                 stroke-linejoin=\"round\" stroke-linecap=\"round\" opacity=\"0.45\" \
                 points=\"{}\"/>",
                raw_polyline
            );
            let filtered_polyline = build_polyline(
                &trace.relative_seconds,
                &filtered_points,
                left,
                top,
                plot_width,
                plot_height,
                span,
            );
            let _ = writeln!(
                svg,
                "<polyline fill=\"none\" stroke=\"#E8E8E8\" stroke-width=\"1.8\" \
                 stroke-linejoin=\"round\" stroke-linecap=\"round\" \
                 points=\"{}\"/>",
                filtered_polyline
            );
        } else {
            let _ = writeln!(
                svg,
                "<polyline fill=\"none\" stroke=\"#E8E8E8\" stroke-width=\"1.8\" \
                 stroke-linejoin=\"round\" stroke-linecap=\"round\" \
                 points=\"{}\"/>",
                raw_polyline
            );
        }
    }
    let _ = writeln!(svg, "</svg>");
    svg
}

fn display_polarity(points: &[f64], inverted: bool) -> Vec<f64> {
    if inverted {
        points.iter().map(|value| -*value).collect()
    } else {
        points.to_vec()
    }
}

fn build_polyline(
    relative_seconds: &[f64],
    values: &[f64],
    left: f64,
    top: f64,
    plot_width: f64,
    plot_height: f64,
    span: f64,
) -> String {
    if values.is_empty() || relative_seconds.len() != values.len() {
        return String::new();
    }
    let stride = (values.len().div_ceil(MAX_PLOT_POINTS)).max(1);
    let center_y = top + plot_height * 0.5;
    let amplitude = plot_height * 0.5 - 4.0;
    let mut points = String::with_capacity(values.len().min(MAX_PLOT_POINTS) * 14);
    let mut index = 0usize;
    while index < values.len() {
        let x = left + (((relative_seconds[index] + span) / span).clamp(0.0, 1.0) * plot_width);
        let y = (center_y - values[index].clamp(-1.0, 1.0) * amplitude)
            .clamp(top + 0.5, top + plot_height - 0.5);
        let _ = write!(points, "{:.1},{:.1} ", x, y);
        index += stride;
    }
    if let Some(last_index) = values.len().checked_sub(1) {
        if (values.len() - 1) % stride != 0 {
            let x = left
                + (((relative_seconds[last_index] + span) / span).clamp(0.0, 1.0) * plot_width);
            let y = (center_y - values[last_index].clamp(-1.0, 1.0) * amplitude)
                .clamp(top + 0.5, top + plot_height - 0.5);
            let _ = write!(points, "{:.1},{:.1}", x, y);
        }
    }
    points.trim_end().to_string()
}

fn time_step_for_span(span: f64) -> f64 {
    if span > 6.0 {
        2.0
    } else if span > 3.0 {
        1.0
    } else if span > 1.5 {
        0.5
    } else if span > 0.6 {
        0.2
    } else {
        0.1
    }
}

fn format_time_label(relative_seconds: f64, step: f64) -> String {
    if relative_seconds.abs() < 1e-6 {
        return "0s".to_string();
    }
    if step < 1.0 {
        format!("{:.1}s", relative_seconds)
    } else {
        format!("{:.0}s", relative_seconds)
    }
}

fn escape_xml(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            _ => escaped.push(character),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_record(timestamp_us: u64, adc: [u32; 4], gain: [u16; 4]) -> [u8; 40] {
        let mut record = [0u8; 40];
        record[0..8].copy_from_slice(&timestamp_us.to_le_bytes());
        for index in 0..4 {
            let offset = 8 + index * 4;
            record[offset..offset + 4].copy_from_slice(&adc[index].to_le_bytes());
            let gain_offset = 28 + index * 2;
            record[gain_offset..gain_offset + 2].copy_from_slice(&gain[index].to_le_bytes());
        }
        record
    }

    #[test]
    fn decodes_concatenated_ppg_records() {
        let mut payload = Vec::new();
        payload.extend_from_slice(&make_record(123_456, [10, 20, 30, 40], [1, 2, 3, 4]));
        payload.extend_from_slice(&make_record(133_456, [50, 60, 70, 80], [5, 6, 7, 8]));
        let mut buffer = PpgBuffer::default();
        assert_eq!(append_ppg_payload(&mut buffer, &payload), 2);
        assert_eq!(buffer.samples.len(), 2);
        let first = buffer.samples.front().unwrap();
        assert_eq!(first.timestamp_us, 123_456);
        assert_eq!(first.adc, [10, 20, 30, 40]);
        assert_eq!(first.gain, [1, 2, 3, 4]);
        assert_eq!(append_ppg_payload(&mut buffer, &payload[..39]), 0);
    }

    #[test]
    fn buffer_keeps_most_recent_samples() {
        let mut buffer = PpgBuffer::default();
        for index in 0..1_300u64 {
            buffer.push(PpgSample {
                timestamp_us: index,
                adc: [index as u32; 4],
                gain: [1; 4],
            });
        }
        assert_eq!(buffer.samples.len(), PPG_HISTORY_CAPACITY);
        assert_eq!(buffer.samples.front().unwrap().timestamp_us, 100);
        assert_eq!(buffer.samples.back().unwrap().timestamp_us, 1_299);
    }

    #[test]
    fn bandpass_keeps_pulse_band_and_removes_drift_and_high_tone() {
        let fs = 100.0;
        let samples: Vec<f64> = (0..2_000)
            .map(|index| {
                let t = index as f64 / fs;
                (2.0 * PI * 1.2 * t).sin()
                    + 2.0 * (2.0 * PI * 0.1 * t).sin()
                    + (2.0 * PI * 20.0 * t).sin()
            })
            .collect();
        let filtered = bandpass_filter(&samples, fs);
        let steady = &filtered[1_200..];
        let pulse = tone_amplitude(steady, fs, 1.2);
        let drift = tone_amplitude(steady, fs, 0.1);
        let high = tone_amplitude(steady, fs, 20.0);
        assert!(pulse > 0.8 && pulse < 1.15, "pulse amplitude was {pulse}");
        assert!(drift < 0.15, "drift amplitude was {drift}");
        assert!(high < 0.15, "high tone amplitude was {high}");
    }

    #[test]
    fn build_waveform_limits_window_and_normalizes_channel() {
        let mut buffer = PpgBuffer::default();
        for index in 0..1_200u64 {
            buffer.push(PpgSample {
                timestamp_us: 10_000 + index * 10_000,
                adc: [index as u32, index as u32 * 2, 0, 0],
                gain: [1, 2, 1, 1],
            });
        }
        let trace = build_waveform(&buffer, 1, PPG_WINDOW_SECONDS);
        assert!((trace.window_samples as i64 - 800).abs() <= 2);
        assert!(trace.span_seconds() <= PPG_WINDOW_SECONDS + 0.02);
        let mean_raw = trace.raw.iter().sum::<f64>() / trace.raw.len() as f64;
        let expected_mean =
            (400..1_200).map(|value| value as f64).sum::<f64>() / trace.raw.len() as f64;
        assert!((mean_raw - expected_mean).abs() < 10.0);
    }

    #[test]
    fn svg_contains_trace_and_empty_state() {
        let empty = build_waveform_svg(&Waveform::default(), "ppgq0", 1, true);
        assert!(empty.contains("等待 ppgq0 · Ch1 数据"));
        assert!(!empty.contains("<polyline"));

        let mut buffer = PpgBuffer::default();
        for index in 0..400u64 {
            let phase = index as f64 * 0.05;
            let value = (1_000.0 + 120.0 * phase.sin()) as u32;
            buffer.push(PpgSample {
                timestamp_us: index * 10_000,
                adc: [value, value, value, value],
                gain: [1, 1, 1, 1],
            });
        }
        let trace = build_waveform(&buffer, 1, PPG_WINDOW_SECONDS);
        let svg = build_waveform_svg(&trace, "ppgq1", 1, true);
        assert!(svg.contains("viewBox=\"0 0 760 200\""));
        assert!(svg.contains("带通 0.5–8 Hz"));
        assert!(svg.contains("极性 ×−1"));
        assert!(svg.contains("<polyline"));
        assert!(!svg.contains("NaN"));
        assert!(!svg.contains("inf"));
    }

    #[test]
    fn filtered_display_flips_polarity_by_default() {
        let points = [1.0, -0.5, 0.25];
        assert_eq!(display_polarity(&points, true), [-1.0, 0.5, -0.25]);
        assert_eq!(display_polarity(&points, false), [1.0, -0.5, 0.25]);
    }

    #[test]
    fn normalization_scales_to_max_instead_of_clipping_peaks() {
        let mut values = vec![0.0; 100];
        values[0] = 10.0;
        values[1] = 20.0;
        values[2] = 30.0;
        values[3] = 40.0;
        values[4] = 100.0;
        let normalized = normalize_centered(&values);
        assert!(normalized.iter().all(|value| value.abs() <= 1.0));
        assert!((normalized[4].abs() - 1.0).abs() < 1e-9);
        assert!(normalized[0] < normalized[1]);
        assert!(normalized[1] < normalized[2]);
        assert!(normalized[2] < normalized[3]);
        assert!(normalized[3] < normalized[4]);
        assert!(!normalized
            .iter()
            .any(|value| (value.abs() - 1.05).abs() < 1e-9));
    }

    fn tone_amplitude(samples: &[f64], fs: f64, frequency: f64) -> f64 {
        let mut sine = 0.0;
        let mut cosine = 0.0;
        for (index, value) in samples.iter().enumerate() {
            let phase = 2.0 * PI * frequency * (index as f64 / fs);
            sine += value * phase.sin();
            cosine += value * phase.cos();
        }
        2.0 * (sine * sine + cosine * cosine).sqrt() / samples.len() as f64
    }
}
