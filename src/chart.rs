//! Small, on-demand indexed PNG. No browser, font paths, external chart service
//! or background renderer. Blank time spans do not acquire interpolated data.
use crate::metrics::{Host, Point, Snapshot};
use anyhow::{Result, ensure};
use flate2::{Compression, Crc, write::ZlibEncoder};
use jiff::{Timestamp, tz::TimeZone};
use std::io::Write;

const W: usize = 800;
const H: usize = 344;
const X: usize = 78;
const R: usize = W - 44;
const Y: usize = 86;
const B: usize = H - 52;
const PALETTE: [[u8; 3]; 28] = [
    [18, 21, 30],
    [49, 55, 70],
    [157, 168, 190],
    [240, 244, 253],
    [64, 228, 187],
    [182, 153, 254],
    [255, 137, 71],
    [24, 29, 40],
    [96, 175, 255],
    [39, 40, 78],
    [56, 50, 94],
    [84, 66, 119],
    [137, 87, 135],
    [205, 113, 139],
    [244, 144, 122],
    [255, 182, 117],
    [255, 237, 164],
    [78, 69, 117],
    [43, 45, 79],
    [20, 25, 48],
    [24, 29, 40],
    [29, 34, 52],
    [35, 38, 64],
    [41, 42, 76],
    [49, 46, 87],
    [57, 51, 95],
    [70, 55, 106],
    [81, 62, 114],
];

struct Canvas(Vec<u8>);

impl Canvas {
    fn rect(&mut self, x: usize, y: usize, w: usize, h: usize, c: u8) {
        debug_assert!(x + w <= W && y + h <= H);
        for row in y..y + h {
            let at = row * (W + 1) + x + 1;
            self.0[at..at + w].fill(c);
        }
    }
    fn text(&mut self, x: usize, y: usize, label: &str, scale: usize, color: u8) -> Result<()> {
        // Only fixed, language-neutral marks belong on the raster. The
        // caption and the PNG's UTF-8 description carry the full legend.
        ensure!(
            x + label.chars().count() * 6 * scale <= W && y + 7 * scale <= H,
            crate::language::Msg("server.delivery.chart")
        );
        for (i, s) in label.chars().enumerate() {
            let cols = match s {
                '0' => [62, 81, 73, 69, 62],
                '1' => [0, 66, 127, 64, 0],
                '2' => [66, 97, 81, 73, 70],
                '3' => [33, 65, 69, 75, 49],
                '4' => [24, 20, 18, 127, 16],
                '5' => [39, 69, 69, 69, 57],
                '6' => [60, 74, 73, 73, 48],
                '7' => [1, 113, 9, 5, 3],
                '8' => [54, 73, 73, 73, 54],
                '9' => [6, 73, 73, 41, 30],
                '%' => [99, 19, 8, 100, 99],
                ':' => [0, 0, 54, 0, 0],
                'A' => [126, 9, 9, 9, 126],
                'R' => [127, 9, 25, 41, 70],
                'I' => [0, 65, 127, 65, 0],
                'V' => [31, 32, 64, 32, 31],
                'O' => [62, 65, 65, 65, 62],
                'M' => [127, 2, 12, 2, 127],
                'S' => [38, 73, 73, 73, 50],
                'K' => [127, 8, 20, 34, 65],
                'G' => [62, 65, 73, 73, 122],
                'b' => [127, 72, 68, 68, 56],
                'i' => [0, 68, 125, 64, 0],
                't' => [4, 63, 68, 64, 32],
                's' => [72, 84, 84, 84, 32],
                'k' => [127, 16, 40, 68, 0],
                'h' => [127, 8, 4, 4, 120],
                'd' => [56, 68, 68, 72, 127],
                '↓' => [16, 32, 127, 32, 16],
                '↑' => [4, 2, 127, 2, 4],
                '✓' => [16, 32, 16, 8, 4],
                '!' => [0, 0, 95, 0, 0],
                '.' => [0, 96, 96, 0, 0],
                '-' => [8; 5],
                '+' => [8, 8, 62, 8, 8],
                '/' => [64, 32, 8, 2, 1],
                ' ' => [0; 5],
                _ => anyhow::bail!(crate::language::Msg("server.delivery.chart")),
            };
            for (j, bits) in cols.iter().enumerate() {
                for k in 0..7 {
                    if bits & (1 << k) != 0 {
                        self.rect(x + (i * 6 + j) * scale, y + k * scale, scale, scale, color);
                    }
                }
            }
        }
        Ok(())
    }
    fn line(&mut self, start: (usize, usize), end: (usize, usize), color: u8) {
        let steps = start.0.abs_diff(end.0).max(start.1.abs_diff(end.1)).max(1);
        for n in 0..=steps {
            let lerp = |a, b| (a * (steps - n) + b * n + steps / 2) / steps;
            self.rect(
                lerp(start.0, end.0) - 1,
                lerp(start.1, end.1) - 1,
                3,
                3,
                color,
            );
        }
    }
    fn encode(self) -> Result<Vec<u8>> {
        let mut bytes = Vec::from(*b"\x89PNG\r\n\x1a\n");
        let mut header = [0u8; 13];
        header[..4].copy_from_slice(&(W as u32).to_be_bytes());
        header[4..8].copy_from_slice(&(H as u32).to_be_bytes());
        header[8] = 8;
        header[9] = 3;
        chunk(&mut bytes, b"IHDR", &header);
        chunk(&mut bytes, b"PLTE", PALETTE.as_flattened());
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(&self.0)?;
        chunk(&mut bytes, b"IDAT", &enc.finish()?);
        chunk(&mut bytes, b"IEND", &[]);
        Ok(bytes)
    }
}

fn chunk(bytes: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
    bytes.extend_from_slice(&(data.len() as u32).to_be_bytes());
    bytes.extend_from_slice(tag);
    bytes.extend_from_slice(data);
    let mut crc = Crc::new();
    crc.update(tag);
    crc.update(data);
    bytes.extend_from_slice(&crc.sum().to_be_bytes());
}

// Keep the legend with downloaded images as uncompressed PNG iTXt. Only
// catalog copy enters this chunk. Host names and logs stay out of the PNG.
pub(crate) fn describe(bytes: &mut Vec<u8>, tag: &str, legend: &str) -> Result<()> {
    ensure!(
        bytes.ends_with(b"\0\0\0\0IEND\xaeB\x60\x82")
            && !tag.contains('\0')
            && !legend.contains('\0'),
        crate::language::Msg("server.delivery.chart")
    );
    let end = bytes.split_off(bytes.len() - 12);
    let data = format!("Description\0\0\0{tag}\0\0{legend}");
    chunk(bytes, b"iTXt", data.as_bytes());
    bytes.extend_from_slice(&end);
    Ok(())
}

fn chart_time(ts: i64, zone: Option<&TimeZone>) -> Result<time::OffsetDateTime> {
    let Some(zone) = zone else {
        return crate::util::moscow_time(ts)
            .ok_or(crate::language::Msg("server.delivery.time").into());
    };
    let offset = zone.to_offset(Timestamp::from_second(ts)?);
    time::OffsetDateTime::from_unix_timestamp(ts)?
        .checked_to_offset(time::UtcOffset::from_whole_seconds(offset.seconds())?)
        .ok_or(crate::language::Msg("server.delivery.time").into())
}

fn offset_label(date: time::OffsetDateTime) -> String {
    let seconds = date.offset().whole_seconds();
    let minutes = seconds.unsigned_abs() / 60;
    format!(
        "{}{:02}{:02}",
        if seconds < 0 { '-' } else { '+' },
        minutes / 60,
        minutes % 60
    )
}

// A compact status card for the private bot menu and connector previews.
// Rasterize the landscape on a 200 x 50 pixel grid. Only numeric sensor
// values are placed in the image. Host names and logs stay in the caption.
pub fn cover(s: &Snapshot, now: i64, zone: Option<&TimeZone>) -> Result<Vec<u8>> {
    ensure!(s.ts > 0, crate::language::Msg("server.delivery.snapshot"));
    let mut image = Canvas(vec![0; (W + 1) * H]);
    let ridge = |x: usize, base: usize, peaks: &[(usize, usize)]| -> usize {
        peaks
            .iter()
            .fold(base, |y, (pos, h)| y.min(h + x.abs_diff(*pos) * 2 / 3))
    };
    for x in 0..200usize {
        let grain = (x * 43 + x * x * 5) % 11;
        let far = ridge(
            x,
            37,
            &[
                (86, 20),
                (102, 17),
                (114, 21),
                (124, 25),
                (163, 29),
                (183, 16),
                (197, 21),
            ],
        ) + grain / 6;
        let near = ridge(
            x,
            41,
            &[
                (73, 18),
                (86, 26),
                (96, 28),
                (111, 33),
                (178, 33),
                (187, 26),
                (199, 20),
            ],
        ) + grain / 7;
        for y in 0..50usize {
            let hash = (x * 43 + y * 67 + x * y * 13) % 191;
            let sun = (x as i32 - 147).pow(2) + (y as i32 - 22).pow(2);
            let mut color = if y >= 38 {
                // Reflected light in short horizontal streaks.
                let band = (y * 17 + x / 5 * 7 + x / 5 * y) % 13;
                let offset = (y * 13 % 9) as i32 - 4;
                let dx = (x as i32 - 147 - offset).unsigned_abs() as usize;
                if dx < 5 + band / 2 && y % 3 != 0 {
                    if dx < 4 { 16 } else { 15 }
                } else if dx < 15 && band < 8 {
                    14
                } else if band < 3 {
                    12
                } else {
                    17 + (y - 38) as u8 / 5
                }
            } else if sun < 92 {
                if y == 26 || y == 30 { 15 } else { 16 }
            } else if y < 14 && hash < 2 {
                3
            } else if y > 13 && (x + y * 14) % 69 < 16 && y % 7 == 1 {
                14
            } else {
                9 + (y / 6) as u8 + u8::from(sun < 310)
            };
            if y >= far && y < 38 {
                color = 17;
            }
            if y >= near
                && (y <= 40 || x < 100 + (y - 41) * 3 || x > 178usize.saturating_sub((y - 41) * 3))
            {
                color = 18;
            }
            if y >= 39 && (x < 110 + (y - 39) * 2 || x > 174usize.saturating_sub((y - 39) * 2)) {
                color = 19;
            }
            if x < 78 {
                color = 7;
            } else if x < 98 {
                let t = x - 78;
                let rgb = PALETTE[color as usize];
                let brightness = (rgb[0] as usize + rgb[1] as usize + rgb[2] as usize) / 3;
                color = 20 + ((brightness.saturating_sub(24) * t / 20) / 8).min(7) as u8;
            }
            image.rect(x * 4, y * 4, 4, 4, color);
        }
    }
    for (x, height) in [
        (85, 11),
        (90, 21),
        (95, 14),
        (101, 18),
        (107, 9),
        (111, 13),
        (119, 8),
        (173, 10),
        (178, 14),
        (184, 11),
        (190, 22),
        (197, 29),
    ] {
        for y in 0..height {
            let w = (y / 3).min(1 + y % 4);
            let left = (x - w) * 4;
            let width = ((2 * w + 1) * 4).min(W - left);
            image.rect(left, (45 - height + y) * 4, width, 4, 0);
        }
    }
    // A small stepped mark keeps the cover recognizable in phone previews.
    for i in 0..3 {
        for j in 0..12usize {
            image.rect(
                36 + j * 4,
                42 + i * 14 + (j.abs_diff(5)) * 2,
                4,
                8,
                [3, 6, 2][i],
            );
        }
    }
    image.text(104, 51, "ARIVO", 6, 3)?;
    let reading = chart_time(s.ts, zone)?;
    let offset = if zone.is_some() {
        offset_label(reading)
    } else {
        "MSK".to_owned()
    };
    image.text(
        38,
        135,
        &format!("{:02}:{:02} {offset}", reading.hour(), reading.minute()),
        2,
        2,
    )?;
    let online = now.saturating_sub(s.ts) < 60;
    image.rect(172, 136, 12, 12, if online { 4 } else { 6 });
    image.text(193, 135, if online { "✓" } else { "!" }, 2, 3)?;
    let ratio = |n: Option<u64>, total: u64| {
        n.filter(|_| total > 0)
            .map(|v| 100. * v as f64 / total as f64)
    };
    for (i, (series, value)) in [
        (Series::Cpu, s.usage.cpu),
        (Series::Memory, ratio(s.usage.ram, s.host.total)),
        (Series::Disk, ratio(s.usage.disk, s.host.capacity)),
    ]
    .into_iter()
    .enumerate()
    {
        let x = 38 + i * 253;
        let measured = value.filter(|n| n.is_finite()).map(|n| n.clamp(0., 100.));
        let label = measured.map_or_else(|| "--".into(), |v| format!("{v:.1}%"));
        let (key, color) = series.style();
        series.mark(&mut image, x, 216, 7);
        image.text(x + 38, 218, key, 3, 3)?;
        image.text(x, 251, &label, 5, 3)?;
        image.rect(x, 301, 213, 7, 1);
        if let Some(v) = measured {
            image.rect(x, 301, (v * 2.13).round() as usize, 7, color);
        }
    }
    image.encode()
}

#[derive(Clone, Copy, PartialEq)]
enum Series {
    Cpu,
    Memory,
    Disk,
    Receive,
    Send,
}
impl Series {
    fn value(self, p: &Point, host: &Host) -> Option<f64> {
        let ratio = |n: Option<u64>, total: u64| {
            n.filter(|_| total > 0)
                .map(|v| 100. * v as f64 / total as f64)
        };
        match self {
            Self::Cpu => p.usage.cpu,
            Self::Memory => ratio(p.usage.ram, host.total),
            Self::Disk => ratio(p.usage.disk, host.capacity),
            Self::Receive => p.usage.rx.map(|v| v as f64 / 125000.),
            Self::Send => p.usage.tx.map(|v| v as f64 / 125000.),
        }
        .filter(|v| v.is_finite() && *v >= 0.)
    }
    fn style(self) -> (&'static str, u8) {
        match self {
            Self::Cpu => ("1", 4),
            Self::Memory => ("2", 5),
            Self::Disk => ("3", 8),
            Self::Receive => ("↓", 6),
            Self::Send => ("↑", 8),
        }
    }

    fn mark(self, image: &mut Canvas, x: usize, y: usize, bg: u8) {
        let color = self.style().1;
        match self {
            Self::Cpu => {
                for i in [6, 11, 16] {
                    image.rect(x + i, y, 2, 24, color);
                    image.rect(x, y + i, 24, 2, color);
                }
                image.rect(x + 3, y + 3, 18, 18, color);
                image.rect(x + 6, y + 6, 12, 12, bg);
                image.rect(x + 9, y + 9, 6, 6, color);
            }
            Self::Memory => {
                image.rect(x, y + 5, 28, 14, color);
                for i in [3, 11, 19] {
                    image.rect(x + i, y + 8, 6, 7, bg);
                }
                for i in (2..26).step_by(4) {
                    image.rect(x + i, y + 19, 2, 3, color);
                }
            }
            Self::Disk => {
                image.rect(x, y + 3, 28, 19, color);
                image.rect(x + 2, y + 5, 24, 8, bg);
                image.rect(x + 4, y + 16, 3, 3, bg);
                image.rect(x + 10, y + 16, 3, 3, bg);
            }
            Self::Receive | Self::Send => image.rect(x + 4, y + 4, 16, 16, color),
        }
    }
}

pub fn render(
    points: &[Point],
    host: &Host,
    page: &str,
    now: i64,
    hours: u16,
    zone: Option<&TimeZone>,
) -> Result<Vec<u8>> {
    use Series::*;
    ensure!(
        matches!(hours, 1 | 6 | 24 | 168),
        crate::language::Msg("server.delivery.period")
    );
    ensure!(
        points.len() <= 1441,
        crate::language::Msg("server.delivery.count")
    );
    let channels: &[Series] = match page {
        "/cpu" => &[Cpu],
        "/ram" => &[Memory],
        "/disk" => &[Disk],
        "/traffic" => &[Receive, Send],
        "/status" => &[Cpu, Memory, Disk],
        _ => anyhow::bail!(crate::language::Msg("server.delivery.chart")),
    };
    let end = now;
    let range = i64::from(hours) * 3600;
    let lower = end - range;
    let mut valid = points.iter().filter(|p| {
        p.ts >= lower && p.ts <= end && channels.iter().any(|key| key.value(p, host).is_some())
    });
    let first = valid
        .next()
        .ok_or_else(|| anyhow::anyhow!(crate::language::Msg("server.delivery.empty")))?;
    ensure!(
        valid.any(|p| p.ts > first.ts),
        crate::language::Msg("server.delivery.few")
    );
    // On a fresh host show the available part of the selected window. Keep
    // gaps and the right edge at "now", including downtime after the last sample.
    let start = if end - first.ts < range * 3 / 4 {
        first.ts.min(end - 600)
    } else {
        lower
    };
    let data = || points.iter().filter(|p| p.ts >= start && p.ts <= end);
    let mut image = Canvas(vec![0; (W + 1) * H]);
    image.rect(X, Y, R - X, B - Y, 7);
    image.text(30, 28, "ARIVO", 4, 6)?;
    let net = page == "/traffic";
    for (i, key) in channels.iter().enumerate() {
        let (label, _) = key.style();
        let x = 202 + i * 136;
        key.mark(&mut image, x, 28, 0);
        image.text(x + 38, 29, label, 3, 3)?;
    }
    let peak = data()
        .flat_map(|p| channels.iter().filter_map(move |key| key.value(p, host)))
        .fold(0., f64::max);
    let (upper, scale, unit) = if net {
        let (factor, label) = if peak < 1. {
            (1000., "kbit/s")
        } else if peak >= 1000. {
            (0.001, "Gbit/s")
        } else {
            (1., "Mbit/s")
        };
        let ceiling = ((peak * factor) / 4.).ceil().max(1.) * 4.;
        (ceiling, factor, label)
    } else if channels.len() == 1 {
        ((peak.clamp(1., 100.) / 20.).ceil() * 20., 1., "%")
    } else {
        (100., 1., "%")
    };
    if net {
        image.text(495, 32, unit, 2, 2)?;
    }
    let duration = if hours == 168 {
        "7d".into()
    } else {
        format!("{hours}h")
    };
    if zone.is_some() {
        image.text(R - 35, 32, &duration, 2, 3)?;
    } else {
        image.text(R - 99, 32, &duration, 2, 3)?;
        image.text(R - 35, 32, "MSK", 2, 2)?;
    }
    for i in 0..=4 {
        let y = B - i * (B - Y) / 4;
        image.rect(X, y, R - X + 1, 1, 1);
        let value = upper * i as f64 / 4.;
        let label = if net && value >= 10000. {
            format!("{:.0}K", value / 1000.)
        } else if net {
            format!("{value:.0}")
        } else {
            format!("{value:.0}%")
        };
        // Large counters must still fit in the left margin.
        if label.len() <= 5 {
            image.text(X - label.len() * 12 - 10, y - 7, &label, 2, 2)?;
        }
    }
    for tick in 0..=4 {
        let x = X + tick * (R - X) / 4;
        image.rect(x, Y, 1, B - Y, 1);
        let ts = start + (end - start) * tick as i64 / 4;
        let date = chart_time(ts, zone)?;
        // The same local hour can occur twice. The signed offset under
        // each tick distinguishes these instants without moving samples.
        if zone.is_some() {
            image.text(x - 30, B + 35, &offset_label(date), 2, 2)?;
        }
        let label = if end - start >= 4 * 86400 {
            format!(
                "{:04}-{:02}-{:02}",
                date.year(),
                date.month() as u8,
                date.day()
            )
        } else if end - start > 86400 {
            format!(
                "{:02}-{:02} {:02}:{:02}",
                date.month() as u8,
                date.day(),
                date.hour(),
                date.minute()
            )
        } else {
            format!("{:02}:{:02}", date.hour(), date.minute())
        };
        image.text(
            (x - label.len() * 6).min(W - label.len() * 12),
            B + 17,
            &label,
            2,
            2,
        )?;
    }
    for key in channels.iter().rev() {
        let (_, color) = key.style();
        let mut prev = None;
        for p in data() {
            let Some(v) = key.value(p, host) else {
                prev = None;
                continue;
            };
            let x = X + (p.ts - start) as usize * (R - X) / (end - start) as usize;
            let y = B - ((v * scale / upper).clamp(0., 1.) * (B - Y) as f64).round() as usize;
            let step = p.step.clamp(1, if hours == 168 { 600 } else { 60 });
            if let Some((ts, prior_step, position)) = prev
                && (1..=step.max(prior_step) * 3 / 2).contains(&(p.ts - ts))
            {
                image.line(position, (x, y), color);
            } else {
                image.rect(x - 1, y - 1, 3, 3, color);
            }
            prev = Some((p.ts, step, (x, y)));
        }
    }
    image.encode()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::Usage;
    use std::io::Read;
    fn pixels(png: &[u8]) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        let mut cursor = 8;
        while cursor < png.len() {
            let len = u32::from_be_bytes(png[cursor..cursor + 4].try_into()?) as usize;
            if &png[cursor + 4..cursor + 8] == b"IDAT" {
                flate2::read::ZlibDecoder::new(&png[cursor + 8..cursor + 8 + len])
                    .read_to_end(&mut bytes)?;
            }
            cursor += len + 12;
        }
        ensure!(bytes.len() == (W + 1) * H, "Incorrect PNG size");
        Ok(bytes)
    }

    #[test]
    fn neutral_bitmap_and_utf8_legend_never_silently_drop_glyphs() -> Result<()> {
        let mut canvas = Canvas(vec![0; (W + 1) * H]);
        let source = "Ёж · ÄÖÜäöüß · 12,5 % · 🔒 · 1 GiB";
        assert!(canvas.text(0, 0, source, 1, 3).is_err());
        assert!(canvas.text(W - 2, 0, "1", 1, 3).is_err());
        for (i, symbol) in "1234567890%:.-/kMGbitsdh↓↑✓!".chars().enumerate() {
            let at = i * 12;
            canvas.text(at, 0, &symbol.to_string(), 2, 3)?;
            assert!(
                (0..14).any(|y| canvas.0[y * (W + 1) + at + 1..y * (W + 1) + at + 11].contains(&3))
            );
        }
        let mut png = canvas.encode()?;
        let original = pixels(&png)?;
        describe(&mut png, "de", source)?;
        let data = format!("Description\0\0\0de\0\0{source}");
        let at = png.windows(4).position(|bytes| bytes == b"iTXt").unwrap();
        let size = u32::from_be_bytes(png[at - 4..at].try_into()?) as usize;
        assert_eq!(size, data.len());
        assert_eq!(&png[at + 4..at + 4 + size], data.as_bytes());
        let mut crc = Crc::new();
        crc.update(&png[at..at + 4 + size]);
        assert_eq!(crc.sum().to_be_bytes(), png[at + 4 + size..at + 8 + size]);
        assert_eq!(pixels(&png)?, original);
        assert!(describe(&mut png, "en", "bad\0description").is_err());
        Ok(())
    }

    #[test]
    fn recipient_zone_changes_clock_labels_without_shifting_samples_across_dst() -> Result<()> {
        let zone = TimeZone::get("Europe/Berlin")?;
        let end = 1_729_989_000 + 3600;
        let first = chart_time(end - 3600, Some(&zone))?;
        let last = chart_time(end, Some(&zone))?;
        assert_eq!(first.time(), last.time());
        assert_eq!(offset_label(first), "+0200");
        assert_eq!(offset_label(last), "+0100");
        assert_eq!(
            offset_label(chart_time(end, Some(&TimeZone::get("America/St_Johns")?))?),
            "-0230"
        );
        let points = (0..=60)
            .map(|i| Point {
                ts: end - 3600 + i * 60,
                step: 60,
                usage: Usage {
                    cpu: Some(i as f64),
                    ..Default::default()
                },
                cpu_max: None,
                ram_max: None,
            })
            .collect::<Vec<_>>();
        let chart = |zone| render(&points, &Host::default(), "/cpu", end, 1, zone);
        let legacy = pixels(&chart(None)?)?;
        let local = pixels(&chart(Some(&zone))?)?;
        let plot = Y * (W + 1)..(B + 1) * (W + 1);
        assert_eq!(legacy[plot.clone()], local[plot]);
        assert_ne!(legacy[(B + 1) * (W + 1)..], local[(B + 1) * (W + 1)..]);
        let snapshot = Snapshot {
            ts: end,
            ..Default::default()
        };
        assert_ne!(
            cover(&snapshot, end, None)?,
            cover(&snapshot, end, Some(&zone))?
        );
        Ok(())
    }

    #[test]
    fn short_history_fills_the_chart_but_does_not_invent_new_measurements() -> Result<()> {
        let now = 1_800_000_000;
        for (hours, step, points) in [(6, 60, 30), (168, 600, 4), (168, 600, 250)] {
            let rows = (1..=points)
                .rev()
                .map(|n| Point {
                    ts: now - n * step,
                    step,
                    usage: Usage {
                        cpu: Some(10.),
                        ..Default::default()
                    },
                    cpu_max: None,
                    ram_max: None,
                })
                .collect::<Vec<_>>();
            let image = pixels(&render(&rows, &Host::default(), "/cpu", now, hours, None)?)?;
            let present = |x: usize| (Y..=B).any(|y| image[y * (W + 1) + x + 1] == 4);
            assert!(present(X + 2) && present((X + R) / 2));
            assert!(!present(R));
        }
        Ok(())
    }

    #[test]
    fn selected_period_excludes_older_samples_and_keeps_weekly_buckets_connected() -> Result<()> {
        let host = Host::default();
        let end = 1_800_000_000;
        let point = |ts, step| Point {
            ts,
            step,
            usage: Usage {
                cpu: Some(20.),
                ..Default::default()
            },
            cpu_max: None,
            ram_max: None,
        };
        for hours in [1u16, 6, 24, 168] {
            let start = end - i64::from(hours) * 3600;
            assert!(
                render(
                    &[point(start - 1, 60), point(end, 60)],
                    &host,
                    "/cpu",
                    end,
                    hours,
                    None
                )
                .is_err()
            );
            assert!(
                render(
                    &[point(start, 60), point(end, 60)],
                    &host,
                    "/cpu",
                    end,
                    hours,
                    None
                )
                .is_ok()
            );
        }
        assert!(
            render(
                &[point(end - 60, 60), point(end, 60)],
                &host,
                "/cpu",
                end,
                2,
                None
            )
            .is_err()
        );
        let points = (0..=1008)
            .filter(|i| *i < 483 || *i > 526)
            .map(|i| point(end - 604800 + i * 600, 600))
            .collect::<Vec<_>>();
        let png = render(&points, &host, "/cpu", end, 168, None)?;
        let mut raw = Vec::new();
        let mut pos = 8;
        while pos < png.len() {
            let len = u32::from_be_bytes(png[pos..pos + 4].try_into()?) as usize;
            if &png[pos + 4..pos + 8] == b"IDAT" {
                flate2::read::ZlibDecoder::new(&png[pos + 8..pos + 8 + len])
                    .read_to_end(&mut raw)?;
            }
            pos += 12 + len;
        }
        let pixel = |x: usize| (Y..=B).any(|y| raw[y * (W + 1) + x + 1] == 4);
        assert!((X + 1..X + 300).all(pixel));
        assert!(!pixel((X + R) / 2));
        Ok(())
    }

    #[test]
    fn png_is_bounded_decodable_and_leaves_a_real_gap_blank() -> Result<()> {
        let now = 1_800_000_000;
        let points = (0..1440)
            .filter(|i| *i < 660 || *i > 760)
            .map(|i| {
                let x = i as f64;
                Point {
                    ts: now - (1440 - i) * 60,
                    step: 60,
                    usage: Usage {
                        cpu: Some(
                            12. + 6. * (x / 33.).sin()
                                + 5. * (x / 13.).sin()
                                + 55. * (x / 57.).cos().powi(42),
                        ),
                        ram: Some(
                            (48. + 11. * (x / 120.).cos() + 4. * (x / 20.).sin() + x / 90.) as u64,
                        ),
                        ..Default::default()
                    },
                    cpu_max: None,
                    ram_max: None,
                }
            })
            .collect::<Vec<_>>();
        let started = std::time::Instant::now();
        let data = render(
            &points,
            &Host {
                total: 100,
                ..Default::default()
            },
            "/status",
            now,
            24,
            None,
        )?;
        println!(
            "chart render us={} png_bytes={} canvas_bytes={}",
            started.elapsed().as_micros(),
            data.len(),
            (W + 1) * H
        );
        assert!(data.len() < 64 * 1024);
        assert_eq!(&data[0..8], b"\x89PNG\r\n\x1a\n");
        let mut cursor = 8;
        let mut raw = vec![];
        while cursor < data.len() {
            let len = u32::from_be_bytes(data[cursor..cursor + 4].try_into()?) as usize;
            let tag = &data[cursor + 4..cursor + 8];
            let end = cursor + 8 + len;
            let mut crc = Crc::new();
            crc.update(&data[cursor + 4..end]);
            assert_eq!(crc.sum().to_be_bytes(), data[end..end + 4]);
            if tag == b"IDAT" {
                flate2::read::ZlibDecoder::new(&data[cursor + 8..end]).read_to_end(&mut raw)?;
            }
            cursor = end + 4;
        }
        assert_eq!(raw.len(), (W + 1) * H);
        for color in [4, 5] {
            assert!(raw.iter().filter(|c| **c == color).count() > 1500);
            assert!((Y..=B).all(|y| raw[y * (W + 1) + (X + R) / 2 + 1] != color));
        }
        if let Some(path) = std::env::var_os("ARIVO_TEST_CHART") {
            std::fs::write(path, data)?;
        }
        assert!(
            render(
                &[],
                &Host {
                    total: 100,
                    ..Default::default()
                },
                "/status",
                now,
                24,
                None,
            )
            .is_err()
        );
        assert!(
            render(
                &points[..1],
                &Host {
                    total: 100,
                    ..Default::default()
                },
                "/status",
                now,
                24,
                None,
            )
            .is_err()
        );
        Ok(())
    }
    #[test]
    fn separate_views_are_distinct_small_and_never_fill_missing_intervals() -> Result<()> {
        use std::collections::BTreeSet;
        let now = crate::now() / 60 * 60;
        let host = Host {
            total: 10_000,
            capacity: 1_000_000,
            ..Default::default()
        };
        let points = (0..1440)
            .filter(|i| *i < 660 || *i > 760)
            .map(|i| {
                let x = i as f64;
                Point {
                    ts: now - (1440 - i) * 60,
                    step: 60,
                    usage: Usage {
                        cpu: Some(
                            14. + 7. * (x / 33.).sin()
                                + 4. * (x / 13.).sin()
                                + 61. * (x / 57.).cos().powi(42),
                        ),
                        ram: Some(
                            (2100. + 430. * (x / 150.).cos() + 90. * (x / 18.).sin() + x * 0.6)
                                as u64,
                        ),
                        disk: Some(70000 + i as u64 * 10 + (i / 400) as u64 * 4900),
                        rx: Some(
                            (250000.
                                + 190000. * (x / 50.).sin()
                                + 2100000. * (x / 39.).cos().powi(30))
                                as u64,
                        ),
                        tx: Some(
                            (135000.
                                + 110000. * (x / 50.).cos()
                                + 530000. * (x / 71.).sin().powi(22))
                                as u64,
                        ),
                        ..Default::default()
                    },
                    cpu_max: None,
                    ram_max: None,
                }
            })
            .collect::<Vec<_>>();
        let mut images = BTreeSet::new();
        for page in ["/start", "/status", "/cpu", "/ram", "/disk", "/traffic"] {
            let time = std::time::Instant::now();
            let png = if page == "/start" {
                let s = Snapshot {
                    host: host.clone(),
                    ts: now,
                    usage: Usage {
                        cpu: Some(15.7),
                        ram: Some(2530),
                        disk: Some(99_000),
                        ..Default::default()
                    },
                    ..Default::default()
                };
                cover(&s, now, None)?
            } else {
                render(&points, &host, page, now, 24, None)?
            };
            println!(
                "image {page} us={} bytes={}",
                time.elapsed().as_micros(),
                png.len()
            );
            assert!(png.len() < 64 * 1024);
            assert!(images.insert(crate::util::digest(&png)));
            let mut cursor = 8;
            let mut raw = vec![];
            while cursor < png.len() {
                let len = u32::from_be_bytes(png[cursor..cursor + 4].try_into()?) as usize;
                if &png[cursor + 4..cursor + 8] == b"IDAT" {
                    flate2::read::ZlibDecoder::new(&png[cursor + 8..cursor + 8 + len])
                        .read_to_end(&mut raw)?;
                }
                cursor += len + 12;
            }
            assert_eq!(raw.len(), (W + 1) * H);
            assert!(raw.iter().all(|v| (*v as usize) < PALETTE.len()));
            if page != "/start" {
                assert!(
                    (Y..=B).all(|y| !matches!(raw[y * (W + 1) + (X + R) / 2 + 1], 4 | 5 | 6 | 8))
                );
            }
            if let Some(dir) = std::env::var_os("ARIVO_TEST_IMAGES") {
                std::fs::write(
                    std::path::Path::new(&dir).join(format!("{}.png", &page[1..])),
                    png,
                )?;
            }
        }
        assert!(cover(&Snapshot::default(), now, None).is_err());
        Ok(())
    }
}
