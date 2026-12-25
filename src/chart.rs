//! Small, on-demand indexed PNG. No browser, font paths, external chart service
//! or background renderer. Blank time spans do not acquire interpolated data.
use crate::metrics::Point;
use anyhow::{Result, ensure};
use flate2::{Compression, Crc, write::ZlibEncoder};
use std::io::Write;

const W: usize = 800;
const H: usize = 344;
const X: usize = 78;
const R: usize = W - 44;
const Y: usize = 86;
const B: usize = H - 52;
const PALETTE: [[u8; 3]; 8] = [
    [18, 21, 30],
    [49, 55, 70],
    [157, 168, 190],
    [240, 244, 253],
    [64, 228, 187],
    [182, 153, 254],
    [255, 137, 71],
    [24, 29, 40],
];

struct Canvas(Vec<u8>);

impl Canvas {
    fn rect(&mut self, x: usize, y: usize, w: usize, h: usize, c: u8) {
        for row in y..y + h {
            let at = row * (W + 1) + x + 1;
            self.0[at..at + w].fill(c);
        }
    }
    fn text(&mut self, x: usize, y: usize, label: &str, scale: usize, color: u8) {
        // Fixed five-column glyphs cover just the axes, clock and series labels.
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
                'C' => [62, 65, 65, 65, 34],
                'P' => [127, 9, 9, 9, 6],
                'U' => [63, 64, 64, 64, 63],
                'M' => [127, 2, 12, 2, 127],
                'S' => [38, 73, 73, 73, 50],
                'K' => [127, 8, 20, 34, 65],
                _ => [0; 5],
            };
            for (j, bits) in cols.iter().enumerate() {
                for k in 0..7 {
                    if bits & (1 << k) != 0 {
                        self.rect(x + (i * 6 + j) * scale, y + k * scale, scale, scale, color);
                    }
                }
            }
        }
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
        let mut chunk = |tag: &[u8; 4], data: &[u8]| {
            bytes.extend_from_slice(&(data.len() as u32).to_be_bytes());
            bytes.extend_from_slice(tag);
            bytes.extend_from_slice(data);
            let mut crc = Crc::new();
            crc.update(tag);
            crc.update(data);
            bytes.extend_from_slice(&crc.sum().to_be_bytes());
        };
        let mut header = [0u8; 13];
        header[..4].copy_from_slice(&(W as u32).to_be_bytes());
        header[4..8].copy_from_slice(&(H as u32).to_be_bytes());
        header[8] = 8;
        header[9] = 3;
        chunk(b"IHDR", &header);
        chunk(b"PLTE", PALETTE.as_flattened());
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(&self.0)?;
        chunk(b"IDAT", &enc.finish()?);
        chunk(b"IEND", &[]);
        Ok(bytes)
    }
}

/// CPU and memory in percent, up to 24h, from the existing minute history.
pub fn render(points: &[Point], total: u64, now: i64) -> Result<Vec<u8>> {
    ensure!(points.len() <= 1441, "Слишком много измерений");
    let end = now / 60 * 60;
    let usable = |p: &&Point| {
        p.ts >= end - 86400
            && p.ts <= end
            && (p.usage.cpu.is_some() || p.usage.ram.is_some() && total > 0)
    };
    let mut valid = points.iter().filter(usable);
    let first = valid
        .next()
        .ok_or_else(|| anyhow::anyhow!("Пока нет измерений"))?;
    ensure!(valid.any(|p| p.ts > first.ts), "Пока мало измерений");
    let start = first.ts.min(end - 600);
    let mut image = Canvas(vec![0; (W + 1) * H]);
    image.rect(X, Y, R - X, B - Y, 7);
    image.text(30, 28, "ARIVO", 4, 6);
    image.rect(228, 32, 16, 16, 4);
    image.text(255, 29, "CPU", 3, 3);
    image.rect(363, 32, 16, 16, 5);
    image.text(390, 29, "RAM", 3, 3);
    image.text(R - 35, 32, "MSK", 2, 2);
    for percent in [0, 25, 50, 75, 100] {
        let y = B - percent * (B - Y) / 100;
        image.rect(X, y, R - X + 1, 1, 1);
        let label = format!("{percent}%");
        image.text(X - label.len() * 12 - 10, y - 7, &label, 2, 2);
    }
    for tick in 0..=4 {
        let x = X + tick * (R - X) / 4;
        image.rect(x, Y, 1, B - Y, 1);
        let ts = start + (end - start) * tick as i64 / 4;
        let minutes = (ts / 60 + 180).rem_euclid(1440);
        image.text(
            x - 30,
            B + 17,
            &format!("{:02}:{:02}", minutes / 60, minutes % 60),
            2,
            2,
        );
    }
    for color in [5, 4] {
        let mut prev = None;
        for p in points.iter().filter(|p| p.ts >= start && p.ts <= end) {
            let value = if color == 4 {
                p.usage.cpu
            } else {
                p.usage
                    .ram
                    .filter(|_| total > 0)
                    .map(|v| 100. * v as f64 / total as f64)
            };
            let Some(v) = value.filter(|v| v.is_finite()) else {
                prev = None;
                continue;
            };
            let x = X + (p.ts - start) as usize * (R - X) / (end - start) as usize;
            let y = B - (v.clamp(0., 100.) * (B - Y) as f64 / 100.).round() as usize;
            if let Some((ts, position)) = prev
                && (1..=90).contains(&(p.ts - ts))
            {
                image.line(position, (x, y), color);
            } else {
                image.rect(x - 1, y - 1, 3, 3, color);
            }
            prev = Some((p.ts, (x, y)));
        }
    }
    image.encode()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::Usage;
    use std::io::Read;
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
        let data = render(&points, 100, now)?;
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
        assert!(render(&[], 100, now).is_err());
        assert!(render(&points[..1], 100, now).is_err());
        Ok(())
    }
}
